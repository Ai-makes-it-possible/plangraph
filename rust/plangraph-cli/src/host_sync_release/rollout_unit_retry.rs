//! Observe one user-manager rerun per eligible unit using a shared deadline.
use pg_worker_core::host_command::capture_with_environment_until;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::Path,
    process::{Command, Output, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[path = "rollout_unit_journal.rs"]
mod journal;

const BUDGET: Duration = Duration::from_secs(30);
const PAUSE: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(200);
const FAILED: &str = "be02cf6855d2428ba40df7e9d022f03d";
const SUCCEEDED: &str = "7ad2d189f7e94e70a38c781354912448";
const STARTED: &str = "39f53479d3a045ac8e11786248231fbf";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Boundary {
    pub(super) unit: String,
    boot: String,
    since_us: u64,
    before: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ResultOfRerun {
    Recovered,
    Failed(String),
    Unknown(&'static str),
}

/// Recognize exact unit names, disallowing option-like or wildcard unit selectors.
fn valid_unit(name: &str) -> bool {
    super::super::restart_plan::valid_unit(name)
        && crate::deploy_manifest::scan::UNIT_EXTENSIONS
            .iter()
            .any(|extension| name.ends_with(extension))
}

/// Read Linux's boot identity so later reprobes cannot classify a different boot's execution.
pub(in crate::host_sync::release) fn boot_id() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// Invoke a health probe inside the batch deadline, leaving manager jobs alone on timeout.
fn output(repo: &Path, deadline: Instant, command: &mut Command) -> Result<Output, &'static str> {
    capture_with_environment_until(command.current_dir(repo).stdin(Stdio::null()), deadline)
        .map_err(|_| "manager observation was unavailable before the deadline")
}

/// Read typed manager fields for exactly one unit.
fn show(
    repo: &Path,
    deadline: Instant,
    unit: &str,
) -> Result<BTreeMap<String, String>, &'static str> {
    let reply = output(
        repo,
        deadline,
        Command::new("systemctl").args([
            "--user",
            "show",
            "--no-pager",
            "--property=Id,Type,ActiveState,SubState,Result,InvocationID",
            "--",
            unit,
        ]),
    )?;
    if !reply.status.success() {
        return Err("manager did not return unit state");
    }
    let properties: BTreeMap<_, _> = std::str::from_utf8(&reply.stdout)
        .map_err(|_| "invalid unit state")?
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
    if properties.get("Id").map(String::as_str) != Some(unit) {
        return Err("manager did not identify the requested unit");
    }
    Ok(properties)
}

/// Ignore empty and zero invocation identities from an inactive service.
pub(in crate::host_sync::release) fn invocation(value: &str) -> Option<String> {
    (value.len() == 32
        && value.bytes().all(|byte| byte.is_ascii_hexdigit())
        && value.bytes().any(|byte| byte != b'0'))
    .then(|| value.to_ascii_lowercase())
}

/// Obtain the failed invocation that is still visible before another activation.
pub(super) fn residual(repo: &Path, unit: &str) -> Result<Option<String>, &'static str> {
    if !valid_unit(unit) {
        return Err("invalid manager unit name");
    }
    let properties = show(repo, Instant::now() + Duration::from_secs(2), unit)?;
    let state = properties
        .get("ActiveState")
        .ok_or("manager omitted unit state")?;
    if state != "failed" {
        return Ok(None);
    }
    Ok(Some(
        properties
            .get("InvocationID")
            .and_then(|id| invocation(id))
            .ok_or("manager omitted the failed invocation identity")?,
    ))
}

/// Capture before-dispatch state, submit exactly one manager request, and observe its results.
pub(super) fn rerun(repo: &Path, units: &[String]) -> Vec<(Boundary, ResultOfRerun)> {
    rerun_with_budget(repo, units, BUDGET, PAUSE)
}

/// Drive the same manager path with an explicit budget for focused fixture coverage.
fn rerun_with_budget(
    repo: &Path,
    units: &[String],
    budget: Duration,
    pause: Duration,
) -> Vec<(Boundary, ResultOfRerun)> {
    if units.is_empty() {
        return Vec::new();
    }
    let deadline = Instant::now() + budget;
    std::thread::sleep(pause.min(budget));
    let boot = boot_id();
    let mut boundaries = Vec::new();
    let mut refused = Vec::new();
    for unit in units {
        let valid = valid_unit(unit);
        let properties = valid.then(|| show(repo, deadline, unit)).transpose();
        let mut boundary = Boundary {
            unit: unit.clone(),
            boot: boot.clone(),
            since_us: 0,
            before: None,
        };
        if let Ok(Some(properties)) = properties {
            boundary.before = properties.get("InvocationID").and_then(|id| invocation(id));
            boundaries.push(boundary);
        } else {
            refused.push((
                boundary,
                ResultOfRerun::Unknown("manager boundary could not be captured"),
            ));
        }
    }
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| elapsed.as_micros().try_into().ok())
        .unwrap_or(0);
    if !boundaries.is_empty() && since != 0 && Instant::now() < deadline {
        for boundary in &mut boundaries {
            boundary.since_us = since;
        }
        let names = boundaries.iter().map(|boundary| boundary.unit.as_str());
        // A nonzero client status cannot tell whether the manager accepted work before it disconnected.
        let _ = output(
            repo,
            deadline,
            Command::new("systemctl")
                .args(["--user", "--no-block", "start", "--"])
                .args(names),
        );
    }
    refused.extend(observe_batch(repo, boundaries, deadline));
    refused
}

/// Observe pending reruns read-only, with one new observation budget for the batch.
pub(super) fn reprobe(repo: &Path, boundaries: Vec<Boundary>) -> Vec<(Boundary, ResultOfRerun)> {
    observe_batch(repo, boundaries, Instant::now() + BUDGET)
}

/// Observe every unfinished unit against the same absolute deadline.
fn observe_batch(
    repo: &Path,
    boundaries: Vec<Boundary>,
    deadline: Instant,
) -> Vec<(Boundary, ResultOfRerun)> {
    let boot = boot_id();
    let mut pending: Vec<_> = boundaries
        .into_iter()
        .map(|boundary| (boundary, None, "no fresh manager completion"))
        .collect();
    let mut settled = Vec::new();
    while !pending.is_empty() && Instant::now() < deadline {
        pending.retain_mut(|(boundary, healthy, cause)| {
            if boot.is_empty() || boundary.boot != boot || !valid_unit(&boundary.unit) {
                settled.push((
                    boundary.clone(),
                    ResultOfRerun::Unknown("manager boundary is unavailable for this boot"),
                ));
                return false;
            }
            if boundary.since_us == 0 {
                let cause = show(repo, deadline, &boundary.unit)
                    .err()
                    .unwrap_or("no dispatch boundary ties manager results to this rerun");
                settled.push((boundary.clone(), ResultOfRerun::Unknown(cause)));
                return false;
            }
            match observe_one(repo, deadline, boundary, healthy) {
                Ok(Some(result)) => {
                    settled.push((boundary.clone(), result));
                    false
                }
                Ok(None) => true,
                Err(reason) => {
                    *cause = reason;
                    true
                }
            }
        });
        if !pending.is_empty() {
            std::thread::sleep(POLL.min(deadline.saturating_duration_since(Instant::now())));
        }
    }
    settled.extend(
        pending
            .into_iter()
            .map(|(boundary, _, reason)| (boundary, ResultOfRerun::Unknown(reason))),
    );
    settled
}

/// Confirm recovery only from a fresh completion or a stable long-running invocation.
fn observe_one(
    repo: &Path,
    deadline: Instant,
    boundary: &Boundary,
    healthy: &mut Option<(String, Instant)>,
) -> Result<Option<ResultOfRerun>, &'static str> {
    let manager = show(repo, deadline, &boundary.unit)?;
    let entries = journal::events(repo, deadline, boundary)?;
    let current = manager
        .get("InvocationID")
        .and_then(|id| invocation(id))
        .filter(|id| Some(id) != boundary.before.as_ref());
    // The first witnessed new execution owns the rerun. A later automatic start
    // cannot overwrite a witnessed failed completion of that execution.
    let first = entries
        .first()
        .map(|entry| entry.id.as_str())
        .or(current.as_deref());
    let mut matched = entries
        .iter()
        .filter(|event| Some(event.id.as_str()) == first);
    let state = manager.get("ActiveState").map(String::as_str);
    let kind = manager.get("Type").map(String::as_str);
    let mut success = false;
    let mut failure = false;
    for event in &mut matched {
        success |= event.kind == SUCCEEDED;
        failure |= event.kind == FAILED;
    }
    if success && failure {
        return Err("conflicting manager completion records");
    }
    if failure {
        return Ok(first.map(|id| ResultOfRerun::Failed(id.into())));
    }
    if first.is_some()
        && first == current.as_deref()
        && state == Some("failed")
        && manager
            .get("Result")
            .is_some_and(|value| value != "success" && !value.is_empty())
    {
        return Ok(first.map(|id| ResultOfRerun::Failed(id.into())));
    }
    let exited = state == Some("inactive")
        || (state == Some("active")
            && manager.get("SubState").map(String::as_str) == Some("exited"));
    if kind == Some("oneshot")
        && success
        && exited
        && current.as_deref().is_none_or(|id| Some(id) == first)
    {
        return Ok(Some(ResultOfRerun::Recovered));
    }
    let long = boundary.unit.ends_with(".service") && kind.is_some_and(|kind| kind != "oneshot");
    if !boundary.unit.ends_with(".service")
        && state == Some("active")
        && entries
            .iter()
            .any(|event| Some(event.id.as_str()) == first && event.kind == STARTED)
    {
        return Ok(Some(ResultOfRerun::Recovered));
    }
    if long
        && state == Some("active")
        && manager.get("SubState").map(String::as_str) == Some("running")
        && first == current.as_deref()
    {
        if let Some(id) = current {
            let sample = Instant::now();
            if healthy.as_ref().is_none_or(|(known, _)| *known != id) {
                *healthy = Some((id, sample));
            }
            if let Some((_, initial)) = healthy {
                if deadline.saturating_duration_since(sample) <= PAUSE
                    && sample.duration_since(*initial) >= PAUSE
                {
                    return Ok(Some(ResultOfRerun::Recovered));
                }
            }
            return Ok(None);
        }
    }
    *healthy = None;
    Ok(None)
}

#[cfg(all(test, target_os = "linux"))]
#[test]
/// Multiple incomplete units share one deadline and one batched start.
fn unit_reruns_share_one_observation_deadline() {
    const FIXTURE: &str = "PG_UNIT_RERUN_DEADLINE_FIXTURE";
    let Some(fixture) = std::env::var_os(FIXTURE) else {
        let fixture = tempfile::tempdir().unwrap();
        let tools = fixture.path().join("tools");
        std::fs::create_dir(&tools).unwrap();
        pg_worker_core::executable_test_support::write_ready_executable(
            tools.join("systemctl"),
            br#"#!/bin/sh
if [ "$2" = --no-block ]; then
    shift 4
    printf '%s\n' "$*" >> "$PG_UNIT_RERUN_DEADLINE_FIXTURE/starts"
else
    for unit do :; done
    if [ "$unit" = second.service ] && [ -e "$PG_UNIT_RERUN_DEADLINE_FIXTURE/starts" ]; then
        printf 'Id=%s\nType=notify\nActiveState=active\nSubState=running\nResult=success\nInvocationID=22222222222222222222222222222222\n' "$unit"
        printf 'healthy\n' >> "$PG_UNIT_RERUN_DEADLINE_FIXTURE/long-samples"
    else
        printf 'Id=%s\nType=oneshot\nActiveState=activating\nResult=success\nInvocationID=11111111111111111111111111111111\n' "$unit"
    fi
fi
"#,
        );
        pg_worker_core::executable_test_support::write_ready_executable(
            tools.join("journalctl"),
            b"#!/bin/sh\nexit 0\n",
        );
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(FIXTURE, fixture.path())
            .env("PATH", tools)
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{output:?}"
        );
        return;
    };
    let fixture = Path::new(&fixture);
    let started = Instant::now();
    let observed = rerun_with_budget(
        fixture,
        &["first.service".into(), "second.service".into()],
        Duration::from_millis(600),
        Duration::ZERO,
    );
    assert!(started.elapsed() < Duration::from_millis(1100));
    assert_eq!(observed.len(), 2);
    assert!(observed
        .iter()
        .all(|(_, status)| matches!(status, ResultOfRerun::Unknown(_))));
    assert!(std::fs::read_to_string(fixture.join("long-samples"))
        .unwrap()
        .contains("healthy"));
    assert_eq!(
        std::fs::read_to_string(fixture.join("starts")).unwrap(),
        "first.service second.service\n"
    );
    // The same healthy invocation qualifies when the budget admits the final sample.
    std::fs::remove_file(fixture.join("starts")).unwrap();
    let control = rerun_with_budget(
        fixture,
        &["second.service".into()],
        Duration::from_millis(2400),
        Duration::ZERO,
    );
    assert!(matches!(
        control.as_slice(),
        [(boundary, ResultOfRerun::Recovered)] if boundary.unit == "second.service"
    ));
}
