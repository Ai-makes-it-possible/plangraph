//! Bind an OpenCode attempt to the operator's gateway and read its response-side identity.
use crate::gateway_finish::settle;
use crate::launch::LaunchSpec;
use pg_worker_core::events::opencode::last_step_reason;
use pg_worker_core::run::record::RunRecord;
use serde_json::{json, Map, Value};
use std::{collections::BTreeSet, time::Duration};
use url::{Host, Url};

#[path = "gateway_witness_http.rs"]
mod http;
#[path = "gateway_witness_rows.rs"]
mod rows;
#[cfg(test)]
#[path = "gateway_witness_tests.rs"]
mod tests;

const SESSION_HEADER: &str = "x-omniroute-session-id";
const WITNESS_KIND: &str = "response-side-gateway-call-log";
const NO_ROWS: &str = "no call-log row for the session tag";
const MODEL_MISMATCH: &str = "gateway call log served model differs from the requested leg";
pub(crate) const UNBOUND: &str = "gateway launch was not bound to the attempt";
type Fetch = fn(&Url) -> Result<Value, &'static str>;

/// The finish hook owns the exact launch binding. No gateway response comes from child output.
pub(crate) struct Attempt {
    binding: Result<Binding, &'static str>,
    fetch: Fetch,
    delay: Duration,
}

struct Binding {
    call_logs: Url,
    tag: String,
    requested: String,
}

struct Served {
    model: String,
    finish: Option<String>,
}

/// Recognize model names that can be served through the configured OmniRoute endpoint.
fn gateway_model(model: &str) -> bool {
    model.split_once('/').is_some_and(|(provider, _)| {
        matches!(
            provider,
            "omniroute" | "mimo" | "opencode" | "opencode-zen" | "opencode-go"
        )
    })
}

/// Tag the exact provider used by this launch and carry its binding to completion.
pub(crate) fn prepare(
    launch: &mut LaunchSpec,
    leg: &Value,
    run: &str,
    job: &str,
) -> Option<Attempt> {
    launch.env.retain(|name, _| {
        !name.eq_ignore_ascii_case(http::TOKEN_ENV)
            && !name.eq_ignore_ascii_case(http::TOKEN_FILE_ENV)
    });
    bind_attempt(launch, leg, run, job, http::configured_endpoint)
}

/// Authenticate only a launch whose active provider targets the trusted management origin.
fn bind_attempt(
    launch: &mut LaunchSpec,
    leg: &Value,
    run: &str,
    job: &str,
    endpoint: impl FnOnce() -> Option<String>,
) -> Option<Attempt> {
    let model = leg["model"].as_str().filter(|model| gateway_model(model))?;
    if leg["harness"] != "opencode" {
        return None;
    }
    let binding = (|| {
        let actual = launch
            .argv
            .windows(2)
            .find(|pair| pair[0] == "--model")
            .map(|pair| pair[1].as_str())
            .filter(|actual| {
                actual.strip_prefix("omniroute/").unwrap_or(actual)
                    == model.strip_prefix("omniroute/").unwrap_or(model)
            })
            .ok_or("gateway launch model differs from the admitted leg")?;
        let (provider, _) = actual
            .split_once('/')
            .ok_or("gateway launch has no selected provider")?;
        let requested = model.strip_prefix("omniroute/").unwrap_or(model);
        let requested = normalized_model(requested, "")
            .ok_or("gateway launch model is not an exact provider-qualified id")?;
        let config = launch
            .env
            .get_mut("OPENCODE_CONFIG_CONTENT")
            .ok_or("gateway launch has no OpenCode provider configuration")?;
        let mut parsed: Value = serde_json::from_str(config)
            .map_err(|_| "gateway launch has invalid OpenCode provider configuration")?;
        let mut base = endpoint()
            .ok_or("gateway endpoint not configured")
            .and_then(|value| management_base(&value).ok_or("gateway endpoint is invalid"))?;
        // Bind the run as well as the per-attempt job. A reused short job id cannot pick up old rows.
        let tag = format!("plangraph-{run}-{job}");
        tag_provider(&mut parsed, provider, &base, &tag)?;
        *config = parsed.to_string();
        let path = format!("{}/api/usage/call-logs", base.path().trim_end_matches('/'));
        base.set_path(&path);
        Ok(Binding {
            call_logs: base,
            tag,
            requested,
        })
    })();
    Some(Attempt {
        binding,
        fetch: http::fetch,
        delay: Duration::from_secs(1),
    })
}

/// Accept TLS endpoints or local HTTP, dropping only the trailing API-version segment.
fn management_base(raw: &str) -> Option<Url> {
    let raw = raw.trim();
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let mut url = Url::parse(raw).ok()?;
    let loopback = match url.host()? {
        Host::Domain("localhost") => true,
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
        Host::Domain(_) => false,
    };
    if (url.scheme() != "https" && !(url.scheme() == "http" && loopback))
        || url.port_or_known_default() == Some(0)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let path = url.path().trim_end_matches('/');
    let path = path.strip_suffix("/v1").unwrap_or(path).to_owned();
    url.set_path(&path);
    Some(url)
}

/// Set the session header on both supported provider layouts after checking every active endpoint.
fn tag_provider(
    config: &mut Value,
    provider: &str,
    gateway: &Url,
    tag: &str,
) -> Result<(), &'static str> {
    let mut found = false;
    for layout in ["provider", "providers"] {
        let Some(block) = config
            .get_mut(layout)
            .and_then(|providers| providers.get_mut(provider))
            .filter(|value| value["disabled"] != true)
            .and_then(Value::as_object_mut)
        else {
            continue;
        };
        let mut endpoints = ["settings", "options"]
            .into_iter()
            .filter_map(|section| block.get(section)?.get("baseURL"))
            .peekable();
        if endpoints.peek().is_none() {
            return Err("selected OpenCode provider has no gateway endpoint");
        }
        if endpoints.any(|url| url.as_str().and_then(management_base).as_ref() != Some(gateway)) {
            return Err("child gateway endpoint differs from witness endpoint");
        }
        found = true;
        tag_headers(block, tag)?;
        let options = block.entry("options").or_insert_with(|| json!({}));
        tag_headers(
            options
                .as_object_mut()
                .ok_or("invalid gateway provider options")?,
            tag,
        )?;
    }
    found
        .then_some(())
        .ok_or("selected OpenCode provider is not configured for the gateway")
}

/// Replace inherited spellings of the tag rather than sending two competing headers.
fn tag_headers(block: &mut Map<String, Value>, tag: &str) -> Result<(), &'static str> {
    let headers = block
        .entry("headers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("invalid gateway provider headers")?;
    headers.retain(|name, _| !name.eq_ignore_ascii_case(SESSION_HEADER));
    headers.insert(SESSION_HEADER.into(), json!(tag));
    Ok(())
}

use rows::{finish_from_log, latest_tagged_row, normalized_model, served_model};
pub(crate) use rows::{finish_reason as row_finish, succeeded};

impl Attempt {
    /// Allow three bounded reads for transport hiccups and late terminal call-log rows.
    fn observe(&self) -> Result<Served, &'static str> {
        let binding = self.binding.as_ref().map_err(|reason| *reason)?;
        let mut query = binding.call_logs.clone();
        query
            .query_pairs_mut()
            .append_pair("sessionTag", &binding.tag)
            .append_pair("limit", "200");
        let mut observed = None;
        let mut fetch_error = NO_ROWS;
        for retry in 0..3 {
            if retry > 0 {
                std::thread::sleep(self.delay);
            }
            let response = match (self.fetch)(&query) {
                Ok(response) => response,
                Err(error) => {
                    fetch_error = error;
                    continue;
                }
            };
            let Some(rows) = response.as_array() else {
                fetch_error = "gateway call log response is not a row list";
                continue;
            };
            let models: BTreeSet<_> = rows
                .iter()
                .filter_map(|row| served_model(row, &binding.tag))
                .collect();
            if models.len() > 1 {
                return Err("ambiguous: call log rows name multiple served models");
            }
            if models.iter().any(|model| model != &binding.requested) {
                return Err(MODEL_MISMATCH);
            }
            let Some(row) = latest_tagged_row(rows, &binding.tag) else {
                observed = Some(Err(NO_ROWS));
                continue;
            };
            let Some(model) = served_model(row, &binding.tag) else {
                observed = Some(Err("latest gateway call-log row has no successful model"));
                continue;
            };
            let finish = finish_from_log(binding, row, self.fetch);
            if matches!(finish.as_deref(), Some(reason) if !matches!(reason, "tool_calls" | "tool-calls"))
            {
                return Ok(Served { model, finish });
            }
            observed = Some(Ok(Served { model, finish }));
        }
        observed.unwrap_or(Err(fetch_error))
    }

    /// Set the terminal serving fields before the executor copies them into its attempt record.
    pub(crate) fn record(&self, record: &mut RunRecord, leg: &Value) {
        let run = record
            .get("run_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let job = record
            .get("job_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let result = match &self.binding {
            Ok(binding) if binding.tag != format!("plangraph-{run}-{job}") => {
                Err("gateway witness belongs to a different run attempt")
            }
            _ => self.observe(),
        };
        // The gateway may hold no contents of calls; the run's own last step then names the end.
        // A log that lost an append may end on an earlier step, so it names no reason.
        let cut = record
            .get("events")
            .and_then(Value::as_array)
            .is_some_and(|events| {
                events
                    .iter()
                    .any(|event| event["event"] == "live_log_error")
            });
        let result = result.and_then(|served| {
            let step = crate::review_retry::admitted_stream(record)
                .filter(|_| !cut)
                .and_then(|log| last_step_reason(&log));
            let finish = settle(served.finish.as_deref(), step.as_deref())?;
            Ok((served, finish))
        });
        match result {
            Ok((served, finish)) => {
                record.set("served_model", json!(served.model));
                record.set("served_family", leg["family"].clone());
                record.set("witness_kind", json!(WITNESS_KIND));
                record.set(
                    "served_witness_reason",
                    json!("gateway call log (sessionTag) response-side model"),
                );
                record.set("served_model_mismatch", json!(false));
                let (reason, source) = finish.unzip();
                record.set("finish_reason", json!(reason));
                record.set("finish_reason_source", json!(source));
            }
            Err(reason) => {
                record.set("served_model", json!("unwitnessed"));
                record.set("served_family", json!("unwitnessed"));
                record.set("witness_kind", Value::Null);
                record.set("served_witness_reason", json!(reason));
                record.set("served_model_mismatch", json!(reason == MODEL_MISMATCH));
                let _ = record
                    .push_event(json!({"event":"gateway_witness_unavailable","reason":reason}));
            }
        }
    }
}
