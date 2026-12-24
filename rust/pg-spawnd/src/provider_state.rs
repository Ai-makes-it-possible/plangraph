//! OmniRoute's own limits, read live and never stored: one read per gateway and minute.
//!
//! One GET answers `{"circuitBreakers":[{name,state,retryAfterMs,changedAt?}],
//! "windows":[{models:[..],rateLimitedUntil,changedAt?}]}`. A window lists every model that
//! shares it. Times are used as read and never clamped; the conversion is `reset::capture`.
//! A read that fails, or is older than the minute it was made for, says nothing. So does a window
//! whose time cannot be used: malformed, or absolute without a usable `Date`.

use crate::provider_state_config::Gateway;
use pg_worker_core::{health_until::ProviderState, reset};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, PoisonError},
    time::{Duration, Instant},
};

pub(crate) const TTL: Duration = Duration::from_secs(60);
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BODY: u64 = 1 << 20;
/// Two reads of one relative countdown differ by rounding only.
const SAME_UNTIL_S: u64 = 2;

/// What OmniRoute limits: a provider's circuit breaker or a model's rate-limit window.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Source {
    Breaker(String),
    Window(String),
}

pub(crate) type Snapshot = BTreeMap<Source, ProviderState>;

pub(crate) struct Response {
    pub body: String,
    pub date: Option<String>,
    /// Wall-clock second of the receipt: the anchor of every relative time.
    pub received: i64,
}

#[derive(Default)]
pub(crate) struct Reader {
    tried: Option<Duration>,
    current: Option<Snapshot>,
    /// Each limit's observation and OmniRoute's change time, kept across failed reads so that
    /// an unchanged value keeps its first observation.
    seen: BTreeMap<Source, (Option<i64>, ProviderState)>,
}

impl Reader {
    /// The limits as of the monotonic time `now`; `fetch` runs at most once per `TTL`.
    pub(crate) fn read(
        &mut self,
        now: Duration,
        fetch: impl FnOnce() -> Option<Response>,
    ) -> Option<&Snapshot> {
        if self
            .tried
            .is_none_or(|at| now.saturating_sub(at) >= TTL || now < at)
        {
            self.tried = Some(now);
            self.current = fetch()
                .and_then(|response| Some((parse(&response)?, response.received)))
                .map(|(entries, received)| self.observe(entries, received));
        }
        self.current.as_ref()
    }

    fn observe(&mut self, entries: Vec<Entry>, received: i64) -> Snapshot {
        let mut seen = BTreeMap::<Source, (Option<i64>, ProviderState)>::new();
        for (source, until, changed) in entries {
            let kept = self.seen.get(&source).filter(|(at, old)| {
                *at == changed
                    && match (old.until, until) {
                        (Some(a), Some(b)) => a.abs_diff(b) <= SAME_UNTIL_S,
                        (a, b) => a == b,
                    }
            });
            let state = kept
                .map(|(_, old)| old.clone())
                .unwrap_or_else(|| ProviderState {
                    until,
                    observed_s: changed.unwrap_or(received).min(received),
                });
            if seen
                .get(&source)
                .is_none_or(|(_, best)| deadline(&state) > deadline(best))
            {
                seen.insert(source, (changed, state));
            }
        }
        self.seen = seen;
        self.seen
            .iter()
            .map(|(source, (_, state))| (source.clone(), state.clone()))
            .collect()
    }
}

/// When a limit ends: its own time, else a day after it was first seen.
pub(crate) fn deadline(state: &ProviderState) -> i64 {
    state
        .until
        .unwrap_or_else(|| state.observed_s.saturating_add(86_400))
}

/// (limit, `until`, OmniRoute's own change time)
type Entry = (Source, Option<i64>, Option<i64>);

/// `None` when the body is not the health document: it must not read as "nothing is limited".
fn parse(response: &Response) -> Option<Vec<Entry>> {
    let body: Value = serde_json::from_str(&response.body).ok()?;
    let list = |name: &str| match body.get(name) {
        None => Some(None),
        Some(value) => value.as_array().map(Some),
    };
    let (breakers, windows) = (list("circuitBreakers")?, list("windows")?);
    if breakers.is_none() && windows.is_none() {
        return None;
    }
    let date = response.date.as_deref().and_then(reset::http_date);
    let received = response.received as f64;
    let until = |headers: &[(&str, &str)], body: &str| {
        reset::capture(headers, body, date, received).map(|r| r.reset_at.round() as i64)
    };
    let mut out = Vec::new();
    for row in breakers.into_iter().flatten() {
        let (Some(name), Some("OPEN")) = (row["name"].as_str(), row["state"].as_str()) else {
            continue;
        };
        let relative = row["retryAfterMs"]
            .as_f64()
            .map(|ms| format!("{{\"retryAfterMs\": {ms}}}"))
            .unwrap_or_default();
        out.push((
            Source::Breaker(name.to_owned()),
            until(&[], &relative),
            changed(row),
        ));
    }
    for row in windows.into_iter().flatten() {
        let given = match &row["rateLimitedUntil"] {
            Value::String(text) if !text.trim().is_empty() => text.trim().to_owned(),
            Value::Number(number) => {
                let number = number.as_f64()?;
                (if number >= 1e12 {
                    number / 1000.0
                } else {
                    number
                })
                .to_string()
            }
            _ => continue,
        };
        let Some(at) = until(&[("x-ratelimit-reset", given.as_str())], "") else {
            continue;
        };
        for model in row["models"].as_array().into_iter().flatten() {
            if let Some(model) = model.as_str() {
                out.push((Source::Window(model.to_owned()), Some(at), changed(row)));
            }
        }
    }
    Some(out)
}

/// OmniRoute's own change time (epoch seconds, epoch milliseconds or a date).
fn changed(row: &Value) -> Option<i64> {
    let at = match &row["changedAt"] {
        Value::Number(number) => number
            .as_f64()
            .map(|n| if n >= 1e12 { n / 1000.0 } else { n }),
        Value::String(text) => reset::http_date(text),
        _ => None,
    }?;
    (at > 0.0).then_some(at as i64)
}

/// One authenticated GET without proxy or redirect; anything but a bounded 200 is no answer.
pub(crate) fn fetch(url: &str, key: &str) -> Option<Response> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(HTTP_TIMEOUT))
        .build()
        .into();
    let mut response = agent
        .get(url)
        .header("Authorization", format!("Bearer {key}"))
        .call()
        .ok()?;
    if response.status().as_u16() != 200 {
        return None;
    }
    let received = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    let date = response
        .headers()
        .get("date")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_to_string()
        .ok()?;
    Some(Response {
        body,
        date,
        received,
    })
}

type Binding = (String, String, PathBuf);
static READERS: LazyLock<Mutex<BTreeMap<Binding, Arc<Mutex<Reader>>>>> =
    LazyLock::new(Mutex::default);
static STARTED: LazyLock<Instant> = LazyLock::new(Instant::now);

/// The limits of one configured gateway. Callers of one gateway wait for its single read;
/// another gateway's reader is not held up.
pub(crate) fn snapshot(id: &str, gateway: &Gateway) -> Option<Snapshot> {
    let binding = (
        id.to_owned(),
        gateway.url.clone(),
        gateway.credential.clone(),
    );
    let reader = READERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(binding)
        .or_default()
        .clone();
    let mut reader = reader.lock().unwrap_or_else(PoisonError::into_inner);
    reader
        .read(STARTED.elapsed(), || {
            let key = crate::gateway_witness::management_key(&gateway.credential)?;
            fetch(&gateway.url, &key)
        })
        .cloned()
}

#[cfg(test)]
#[path = "provider_state_tests.rs"]
mod tests;
