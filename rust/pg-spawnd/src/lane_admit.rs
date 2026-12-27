//! Target-host lane checks and native writer registration.
#[path = "native_writer_registration.rs"]
mod registration;
use crate::{
    errors::{RefusalKind, ToolError},
    placement::{parameter, Args},
};
use pg_worker_core::test_postgres::{
    local_status_before, request_bit, request_repo, Requirements, Status, UNAVAILABLE,
};
#[cfg(target_os = "linux")]
pub(crate) use registration::ABANDONED;
use serde_json::Value;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const USAGE: &str = "usage: pg-spawnd lane-admit --state PATH (JSON {prompt, card} on stdin)";
pub(crate) const NO_WRITER_PLACE: &str = "no_writer_place:";
const DIRECT_LIMIT: Duration = Duration::from_secs(60);

/// A forwarded batch has an 810-second launch call inside a sequence of staging,
/// checkout verification and cleanup calls. This budget covers the adapter as a whole.
pub(crate) fn spawn_adapter_budget(batch: bool) -> Duration {
    Duration::from_secs(if batch { 2400 } else { 380 })
}

/// Only a Linux batch writer without supplied epochs claims at registration.
pub(crate) fn claims_at_launch(card: &Value, writer_os: &str) -> Result<bool, String> {
    let supplied = pg_spawnd::lane_claim::supplied(card).map_err(|refusal| refusal.message)?;
    Ok(writer_os == "linux" && card["batch_steps"].is_object() && supplied.is_none())
}

/// The launching adapter can use its own OS only once placement has bound it to this host.
pub(crate) fn spawn_budget(card: &Value) -> Result<Duration, String> {
    let placed = std::env::var("PLANGRAPH_PLACED_HOST").ok();
    let local = std::env::var("PLANGRAPH_HOST_NAME").ok();
    let writer_os = placed
        .filter(|host| !host.is_empty() && Some(host) == local.as_ref())
        .map(|_| std::env::consts::OS);
    spawn_budget_for(card, writer_os)
}

fn spawn_budget_for(card: &Value, writer_os: Option<&str>) -> Result<Duration, String> {
    let claims = claims_at_launch(card, writer_os.unwrap_or_default())?;
    if !card["batch_steps"].is_object() {
        return Ok(spawn_adapter_budget(false));
    }
    if claims || writer_os.is_none() {
        // A forwarded batch has the SSH receipt envelope even with supplied epochs.
        return Ok(spawn_adapter_budget(true));
    }
    // The target's local Python adapter reserves 720 seconds for batch admission.
    Ok(Duration::from_secs(900))
}

/// The batch's work cutoff leaves time to return acquired epochs before the hard limit.
#[derive(Clone, Copy)]
pub(crate) struct AdmissionDeadline {
    pub(crate) work: Instant,
    pub(crate) end: Instant,
}
/// The refusal reasons of the lane guard, as they open a refusal message.
const REASONS: [&str; 5] = [
    "lane_unreadable",
    "lane_collision",
    "lane_too_many_keys",
    "keeper_lanes_unknown",
    UNAVAILABLE,
];

/// The stable reason a refusal message opens with, when the lane guard refused.
pub(crate) fn refusal_reason(message: &str) -> Option<&'static str> {
    REASONS.into_iter().find(|reason| {
        message
            .strip_prefix(reason)
            .is_some_and(|rest| rest.starts_with(':'))
    })
}

/// Admit the launch on stdin against `--state`; print the card to register, which carries the
/// admitted `item_keys` and the mark that they were admitted. Only this verb sets the mark.
pub(crate) fn execute(
    args: &[String],
    input: impl Read,
    out: &mut dyn Write,
) -> Result<(), String> {
    execute_with(args, input, out, admit_lane)
}

/// Parse, validate, and print the CLI request using the supplied admission boundary.
fn execute_with(
    args: &[String],
    mut input: impl Read,
    out: &mut dyn Write,
    admit: impl FnOnce(&Path, &Args, Instant) -> Result<Args, ToolError>,
) -> Result<(), String> {
    let [flag, state] = args else {
        return Err(USAGE.into());
    };
    if flag != "--state" {
        return Err(USAGE.into());
    }
    let mut text = String::new();
    input
        .by_ref()
        .take(4 * 1024 * 1024 + 1)
        .read_to_string(&mut text)
        .map_err(|error| format!("lane-admit input unreadable: {error}"))?;
    if text.len() > 4 * 1024 * 1024 {
        return Err("lane-admit input too large".into());
    }
    let request: Value = serde_json::from_str(&text).map_err(|_| "lane-admit input is not JSON")?;
    let state = PathBuf::from(state);
    let launch = request.get("launch").filter(|value| !value.is_null());
    if let Some(failed) = launch.and_then(|value| value.get("abort")) {
        let record = registration::abort_launch(&state, failed)?;
        return writeln!(out, "{record}").map_err(|error| error.to_string());
    }
    let mut args = Args::new();
    for key in ["prompt", "card"] {
        args.insert(key.into(), request[key].clone());
    }
    if !args["prompt"].is_string() || !args["card"].is_object() {
        return Err("lane-admit input needs a string prompt and an object card".into());
    }
    // The options no host state decides are refused before any run record is read.
    crate::card_sandbox::refuse(&args["card"])?;
    crate::native_writer_host::check_launch_card(&args["card"])?;
    let card = args
        .get_mut("card")
        .and_then(Value::as_object_mut)
        .expect("validated card");
    card.remove("admission_run_id");
    card.remove("lane_admitted");
    let result = if let Some(launch) = launch {
        let mut launch = launch
            .as_object()
            .ok_or("invalid launch registration")?
            .clone();
        launch.extend(args.clone());
        registration::register(&state, &Value::Object(launch), &args, admit)?
    } else {
        admit(&state, &args, Instant::now() + DIRECT_LIMIT).map_err(admission_message)?["card"]
            .clone()
    };
    writeln!(out, "{result}").map_err(|error| error.to_string())
}

/// Apply the lane guard and, for launches, bind the Keeper claim to the run.
fn admit_card(
    state: &Path,
    args: &Args,
    deadline: AdmissionDeadline,
    admit: impl FnOnce(&Path, &Args, Instant) -> Result<Args, ToolError>,
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] claim_at_launch: bool,
) -> Result<Args, String> {
    #[cfg(target_os = "linux")]
    if claim_at_launch {
        return crate::native_writer_host::admit_batch_launch_claim(state, args, deadline, admit);
    }
    admit(state, args, deadline.work).map_err(admission_message)
}

/// Render an admission refusal without the CLI error envelope.
pub(super) fn admission_message(error: ToolError) -> String {
    error.into_error_data().message.into_owned()
}

/// Refuse a held item with the visible run or Keeper claim. A run whose liveness cannot be
/// decided refuses with `lane_unreadable`. The admitted keys and mark replace caller values.
pub(crate) fn admit_lane(state: &Path, args: &Args, deadline: Instant) -> Result<Args, ToolError> {
    let presented = pg_spawnd::lane_claim::supplied(&args["card"])
        .map_err(|refusal| parameter(refusal.message))?
        .unwrap_or_default();
    admit_with(state, args, deadline, |keys, repo, reason| {
        pg_spawnd::lane_keeper::admit_before(keys, repo, reason, &presented, deadline)
    })
}

/// Check local ownership first, confirm the keys with Keeper, then mark the returned card.
fn admit_with(
    state: &Path,
    args: &Args,
    deadline: Instant,
    keeper: impl FnOnce(
        &[String],
        Option<&Path>,
        Option<&str>,
    ) -> Result<bool, pg_spawnd::lane_guard::Refusal>,
) -> Result<Args, ToolError> {
    use pg_spawnd::lane_guard::launch_keys;
    let card = &args["card"];
    let prompt = args["prompt"]
        .as_str()
        .ok_or_else(|| parameter("prompt must be a string"))?;
    let extra = pg_worker_core::writer_batch_input::card_keys(card, None).map_err(parameter)?;
    let keys = launch_keys(prompt, &extra).map_err(parameter)?;
    if keys.is_empty() {
        return Err(parameter(
            "native writer requires at least one plan item in the card or brief",
        ));
    }
    let repo = request_repo(card).map_err(parameter)?;
    check_postgres_fixture(repo, card, &keys, deadline, |project| {
        local_status_before(project, Some(deadline))
    })?;
    let reason = card
        .get("lane_override_reason")
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| parameter("lane override requires a nonblank single-line reason"))
        })
        .transpose()?;
    let override_used = pg_spawnd::lane_launch::check_writer_lanes_before(
        state,
        repo,
        card["push_ref"].as_str(),
        &keys,
        reason,
        deadline,
        keeper,
    )
    .map_err(|refusal| match refusal.code {
        "batch_input" => parameter(refusal.message),
        code => ToolError::Refused {
            kind: RefusalKind::Lane(code),
            message: refusal.message,
            legs: vec![],
        },
    })?;
    let mut admitted = args.clone();
    // Only this guard may say the keys were admitted; a caller-supplied mark is dropped.
    let card = admitted["card"].as_object_mut().expect("card is an object");
    card.remove("item_keys");
    card.remove("lane_override");
    let primary = ["item_key", "item"]
        .into_iter()
        .filter_map(|field| card.get(field).and_then(Value::as_str))
        .find(|key| !key.is_empty())
        .unwrap_or(&keys[0]);
    card.insert("item_key".into(), serde_json::json!(primary));
    card.insert("item_keys".into(), serde_json::json!(keys));
    card.insert("lane_admitted".into(), Value::Bool(true));
    if let Some(reason) = override_used {
        card.insert("lane_override".into(), Value::String(reason));
    }
    Ok(admitted)
}

/// Resolve requirements for the real roster and probe the destination before lane admission.
fn check_postgres_fixture(
    repo: Option<&Path>,
    card: &Value,
    keys: &[String],
    deadline: Instant,
    probe: impl FnOnce(&Path) -> Status,
) -> Result<(), ToolError> {
    let explicit = request_bit(card).map_err(parameter)?;
    let repo = repo.unwrap_or(Path::new("."));
    let specs = (!keys.is_empty())
        .then(|| Requirements::new_before(repo, Some(deadline)))
        .transpose()
        .map_err(parameter)?;
    let pinned = specs
        .as_ref()
        .map(|specs| specs.batch(keys))
        .transpose()
        .map_err(parameter)?
        .unwrap_or_default();
    if explicit || pinned {
        let checkout;
        let project = if let Some(specs) = &specs {
            specs.repo()
        } else {
            checkout =
                Requirements::checkout_root_before(repo, Some(deadline)).map_err(parameter)?;
            &checkout
        };
        let status = probe(project);
        if Instant::now() >= deadline {
            return Err(parameter(pg_spawnd::lane_launch::ADMISSION_TIMEOUT));
        }
        if status != Status::Present {
            #[cfg(target_os = "linux")]
            let detected_host = pg_spawnd::session::local_hostname;
            #[cfg(not(target_os = "linux"))]
            let detected_host = || std::env::var("COMPUTERNAME").unwrap_or_default();
            let host = std::env::var("PLANGRAPH_HOST_NAME")
                .ok()
                .filter(|name| pg_worker_core::fleet_series::valid_host(name))
                .unwrap_or_else(detected_host);
            let host = if pg_worker_core::fleet_series::valid_host(&host) {
                &host
            } else {
                "unknown"
            };
            return Err(ToolError::Refused {
                kind: RefusalKind::Lane(UNAVAILABLE),
                message: format!("{UNAVAILABLE}: {host}: {}", status.label()),
                legs: vec![],
            });
        }
    }
    Ok(())
}

/// Admit against fixture run records and a Keeper response with no open lanes.
#[cfg(test)]
pub(crate) fn admit_fixture(state: &Path, args: &Args) -> Result<Args, ToolError> {
    admit_with(state, args, Instant::now() + DIRECT_LIMIT, |_, _, _| {
        Ok(false)
    })
}

#[cfg(test)]
#[path = "lane_admit_tests.rs"]
mod tests;
