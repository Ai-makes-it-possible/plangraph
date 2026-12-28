//! Target-host lane checks and native writer registration.
#[path = "lane_admit_cpu.rs"]
mod cpu;
#[path = "native_writer_registration.rs"]
mod registration;
use crate::{
    errors::{RefusalKind, ToolError},
    placement::{parameter, Args},
};
use pg_worker_core::admission::{CPU_LOAD, CPU_SHORT};
use pg_worker_core::test_postgres::{
    local_status_before, request_bit, request_repo, Requirements, Status, UNAVAILABLE,
};
pub(crate) use registration::awaiting_supervisor;
#[cfg(target_os = "linux")]
pub(crate) use registration::{
    check_starter, check_supervisor_cutoff, clear_start_failure, fail_supervisor_start,
    failed_record as failed_start_receipt, give_back_supervisor, saved_start_failure,
    settle_failed_start, start_failure, supervisor_rollback_deadline, supervisor_work_deadline,
    ABANDONED, START_READY, START_RELEASE, SUPERVISOR_LOG,
};
use serde_json::Value;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};

const USAGE: &str = "usage: pg-spawnd lane-admit --state PATH (JSON {prompt, card} on stdin)";
pub(crate) const NO_WRITER_PLACE: &str = "no_writer_place:";

/// Keep batch admission on the invoking computer, including on mixed-version fleets.
pub(crate) fn check_batch_placement(
    card: &Value,
    local: Option<&str>,
    target: Option<&str>,
    dispatching: bool,
) -> Result<(), String> {
    if card.get("batch_steps").is_none() {
        return Ok(());
    }
    // Main's remote dispatcher sets both fields. Local review placement sets only the host.
    if let Some(placed) = std::env::var("PLANGRAPH_PLACED_HOST")
        .ok()
        .filter(|placed| !placed.is_empty())
        .filter(|_| {
            std::env::var_os("PLANGRAPH_PLACEMENT_REASON").is_some_and(|reason| !reason.is_empty())
        })
    {
        return Err(format!(
            "batch card arrived by remote dispatch on {placed}. Please start it on {placed}"
        ));
    }
    let detected;
    let local = match local {
        Some(local) => local,
        None => {
            detected = local_batch_host();
            &detected
        }
    };
    for target in [target, card["host"].as_str()].into_iter().flatten() {
        let local_pin = !dispatching
            && (target == local
                || crate::worker_liveness::registry().is_ok_and(|registry| {
                    registry
                        .resolve(local)
                        .zip(registry.resolve(target))
                        .is_some_and(|(local, target)| local.id == target.id)
                }));
        if !local_pin {
            return Err(format!(
                "batch card called on {local} is assigned to {target}. Please start it on {target}"
            ));
        }
    }
    Ok(())
}

/// Resolve the same local computer for the placement probe and launch registration.
pub(crate) fn local_batch_host() -> String {
    crate::prompt::local_host()
        .or_else(|| {
            std::env::var("PLANGRAPH_HOST_NAME")
                .ok()
                .filter(|host| !host.is_empty())
        })
        .or_else(|| {
            #[cfg(target_os = "linux")]
            let detected = Some(pg_spawnd::session::local_hostname());
            #[cfg(not(target_os = "linux"))]
            let detected = std::env::var("COMPUTERNAME").ok();
            detected.filter(|host| !host.is_empty())
        })
        .unwrap_or_else(|| "the calling computer".into())
}

/// Supply the local adapter's full admission window to registration fixtures.
#[cfg(all(test, target_os = "linux"))]
pub(crate) fn test_registration_cutoff() -> f64 {
    std::time::Duration::from_nanos(registration::monotonic_nanos().unwrap()).as_secs_f64() + 180.0
}

/// Only a Linux batch writer without supplied epochs claims at registration.
pub(crate) fn claims_at_launch(card: &Value, writer_os: &str) -> bool {
    writer_os == "linux"
        && card["batch_steps"].is_object()
        && (card["claim_epochs"].is_null()
            || card["claim_epochs"]
                .as_object()
                .is_some_and(|epochs| epochs.is_empty()))
}

/// The batch's work cutoff leaves time to return acquired epochs before the hard limit.
#[derive(Clone, Copy)]
pub(crate) struct AdmissionDeadline {
    pub(crate) work: Instant,
    pub(crate) end: Instant,
}
/// The refusal reasons of the lane guard, as they open a refusal message.
const REASONS: [&str; 7] = [
    "lane_unreadable",
    "lane_collision",
    "lane_too_many_keys",
    "keeper_lanes_unknown",
    UNAVAILABLE,
    CPU_LOAD,
    CPU_SHORT,
];

/// The stable reason a refusal message opens with, when the lane guard refused.
pub(crate) fn refusal_reason(message: &str) -> Option<&'static str> {
    REASONS.into_iter().find(|reason| {
        message
            .strip_prefix(reason)
            .is_some_and(|rest| rest.starts_with(':'))
    })
}

/// Admit a launch on stdin.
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
    admit: impl Fn(&Path, &Args, Option<Instant>) -> Result<Args, ToolError>,
) -> Result<(), String> {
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
    let [flag, state] = args else {
        return Err(USAGE.into());
    };
    if flag != "--state" {
        return Err(USAGE.into());
    }
    let state = PathBuf::from(state);
    let launch = request.get("launch").filter(|value| !value.is_null());
    let mut args = Args::new();
    for key in ["prompt", "card"] {
        args.insert(key.into(), request[key].clone());
    }
    if !args["prompt"].is_string() || !args["card"].is_object() {
        return Err("lane-admit input needs a string prompt and an object card".into());
    }
    let placement = &request["placement"];
    let destination = placement["target"].as_str();
    check_batch_placement(&args["card"], None, destination, destination.is_some())?;
    if placement.is_object() {
        return writeln!(out, r#"["batch-placement-checked"]"#).map_err(|error| error.to_string());
    }
    // The options no host state decides are refused before any run record is read.
    crate::native_writer_host::check_launch_card(&args["card"])?;
    let result = if let Some(launch) = launch {
        pg_spawnd::lane_claim::presented(&args["card"]["claim_epochs"])
            .map_err(|error| error.message)?;
        if !claims_at_launch(&args["card"], std::env::consts::OS) {
            return Err(
                "launch registration requires a Linux batch without supplied epochs".into(),
            );
        }
        crate::card_sandbox::refuse(&args["card"])?;
        let card = args.get_mut("card").unwrap().as_object_mut().unwrap();
        card.remove("admission_run_id");
        card.remove("lane_admitted");
        let mut registration = launch
            .as_object()
            .ok_or("invalid launch registration")?
            .clone();
        registration.extend(args.clone());
        registration::register(
            &state,
            &Value::Object(registration),
            &args,
            |state, args, deadline| admit(state, args, Some(deadline)),
        )?
    } else {
        cpu::retry_before(Instant::now() + cpu::ORDINARY_WAIT_LIMIT, || {
            admit(&state, &args, None).map_err(admission_message)
        })?["card"]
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
) -> Result<Args, String> {
    #[cfg(target_os = "linux")]
    {
        crate::native_writer_host::admit_batch_launch_claim(state, args, deadline, admit)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (state, args, deadline, admit);
        Err("launch registration requires a Linux batch without supplied epochs".into())
    }
}

/// Render an admission refusal without the CLI error envelope.
pub(super) fn admission_message(error: ToolError) -> String {
    error.into_error_data().message.into_owned()
}

/// Refuse a held item with the visible run or Keeper claim. A run whose liveness cannot be
/// decided refuses with `lane_unreadable`. The admitted keys and mark replace caller values.
pub(crate) fn admit_lane(
    state: &Path,
    args: &Args,
    deadline: Option<Instant>,
) -> Result<Args, ToolError> {
    let presented = pg_spawnd::lane_claim::presented(&args["card"]["claim_epochs"])
        .map_err(|error| parameter(error.message))?;
    admit_with(state, args, deadline, |keys, repo, reason| {
        cpu::check_writer()?;
        match deadline {
            Some(deadline) => {
                pg_spawnd::lane_keeper::admit_before(keys, repo, reason, &presented, Some(deadline))
            }
            None => pg_spawnd::lane_keeper::admit(keys, repo, reason, &presented),
        }
    })
}

/// Check local ownership first, confirm the keys with Keeper, then mark the returned card.
fn admit_with(
    state: &Path,
    args: &Args,
    deadline: Option<Instant>,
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
        local_status_before(project, deadline)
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
    if deadline.is_some()
        || ["item_key", "item"].iter().all(|field| {
            card.get(*field)
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        })
    {
        let primary = ["item_key", "item"]
            .into_iter()
            .filter_map(|field| card.get(field).and_then(Value::as_str))
            .find(|key| !key.is_empty())
            .unwrap_or(&keys[0]);
        card.insert("item_key".into(), serde_json::json!(primary));
    }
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
    deadline: Option<Instant>,
    probe: impl FnOnce(&Path) -> Status,
) -> Result<(), ToolError> {
    let explicit = request_bit(card).map_err(parameter)?;
    let repo = repo.unwrap_or(Path::new("."));
    let specs = (!keys.is_empty())
        .then(|| Requirements::new_before(repo, deadline))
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
            checkout = Requirements::checkout_root_before(repo, deadline).map_err(parameter)?;
            &checkout
        };
        let status = probe(project);
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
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
    admit_with(state, args, None, |_, _, _| Ok(false))
}

#[cfg(test)]
#[path = "lane_admit_tests.rs"]
mod tests;
