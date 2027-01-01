//! Match native launch scope against durable run ownership, including remote receipts.
use crate::errors::{RefusalKind, ToolError};
use pg_spawnd::{lane_guard, record_file};
use pg_worker_core::run::{record::run_dir, review_signal::is_origin_copy};
use serde_json::Value;
use std::{
    io::{Seek, Write},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

/// Check run scope before placement and again while the target registers the run.
pub(crate) fn check(state: &Path, card: &Value, keys: &[String]) -> Result<(), ToolError> {
    check_scope(state, card, keys).map_err(|refusal| ToolError::Refused {
        kind: RefusalKind::Lane(refusal.code),
        message: refusal.message,
        legs: vec![],
    })
}

/// Check the reconciled run scope with the same refusal type as local lane admission.
pub(crate) fn check_scope(
    state: &Path,
    card: &Value,
    keys: &[String],
) -> Result<(), lane_guard::Refusal> {
    let wanted_ref = card["push_ref"].as_str();
    if wanted_ref.is_none() && keys.is_empty() {
        return Ok(());
    }
    let unreadable = |name| lane_guard::Refusal {
        code: "lane_unreadable",
        message: format!("lane_unreadable: cannot verify batch ownership of {name}"),
    };
    for row in crate::records::checked_runs(state).map_err(unreadable)? {
        let id = row["run_id"].as_str().expect("checked run identity");
        if !crate::native_writer_policy::writer_record(&row)
            // The origin hands off its released queue row before the target registers.
            || (row["status"] == "queued" && row["origin_receipt"] == true && row["overflow_remote"] != true)
            || pg_worker_core::run_finished(&row).map_err(|_| unreadable(id.to_owned()))?
        {
            continue;
        }
        let directory = run_dir(state, id).map_err(|_| unreadable(id.to_owned()))?;
        let held_keys = lane_guard::record_keys(&row);
        let held_ref = wanted_ref
            .map(|reference| holds_ref(&row, &directory, reference))
            .transpose()
            .map_err(|()| unreadable(format!("{id} native request")))?;
        if keys.iter().any(|key| held_keys.contains(key)) || held_ref == Some(true) {
            return Err(lane_guard::Refusal {
                code: "duplicate_batch",
                message: format!("duplicate_batch: {id}"),
            });
        }
    }
    Ok(())
}

/// Older local writers stored their proposed push ref only in the private launch request.
fn holds_ref(record: &Value, directory: &Path, reference: &str) -> Result<bool, ()> {
    if record["push_ref"] == reference || record["pushed"] == reference {
        return Ok(true);
    }
    if !record["push_ref"].is_null() || is_origin_copy(record) {
        return Ok(false);
    }
    match record_file::read_json(&directory.join("native-request.json")) {
        Ok(request)
            if request["record"]["run_id"] == record["run_id"] && request["card"].is_object() =>
        {
            Ok(request["card"]["push_ref"] == reference)
        }
        Err(record_file::ReadError::Missing) => Ok(false),
        _ => Err(()),
    }
}

/// Check a placement request which carries the card but no brief.
pub(crate) fn check_card(state: &Path, card: &Value) -> Result<(), ToolError> {
    let extra = pg_worker_core::writer_batch_input::card_keys(card, None)
        .map_err(crate::placement::parameter)?;
    let keys = lane_guard::launch_keys("", &extra).map_err(crate::placement::parameter)?;
    check(state, card, &keys)
}

/// Outer timeout for `plangraph batch admit --record-owner-incident`: wraps a 20 s Keeper
/// snapshot read (`batch_admission.rs`) and a subsequent 20 s decision read (`grant.rs`).
const OWNER_INCIDENT_TIMEOUT: Duration = Duration::from_secs(45);

/// Ask the shared batch gate to verify the reconciled roster before the target saves its run.
pub(crate) fn owner_incident_receipt(
    card: &Value,
    deadline: Option<Instant>,
) -> Result<Value, String> {
    const UNAVAILABLE: &str = "batch_size: owner_incident admission unavailable";
    if card["lane_admitted"] != true {
        return Err("batch_size: owner_incident requires an admitted roster".into());
    }
    let repo = card["repo"].as_str().ok_or(UNAVAILABLE)?;
    let mut input = tempfile::tempfile().map_err(|_| UNAVAILABLE)?;
    writeln!(input, "{card}").map_err(|_| UNAVAILABLE)?;
    input.rewind().map_err(|_| UNAVAILABLE)?;
    let mut command = Command::new("plangraph");
    command
        .args(["batch", "admit", "--record-owner-incident", "--repo", repo])
        .stdin(input);
    let limit = Instant::now() + OWNER_INCIDENT_TIMEOUT;
    let output = pg_worker_core::host_command::capture_with_stdin(
        &mut command,
        deadline.map_or(limit, |end| end.min(limit)),
    )
    .map_err(|error| {
        if deadline.is_some() && error.kind() == std::io::ErrorKind::TimedOut {
            "batch_size: owner_incident admission timed out"
        } else {
            UNAVAILABLE
        }
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr.lines().find(|line| line.starts_with("batch_size:"));
        return Err(pg_worker_core::redact::redact(
            reason.unwrap_or(UNAVAILABLE),
        ));
    }
    let receipt: Value = serde_json::from_slice(&output.stdout).map_err(|_| UNAVAILABLE)?;
    if receipt["batch_exception"] != card["batch_exception"]
        || receipt["batch_exception_count"] != 1
    {
        return Err(UNAVAILABLE.into());
    }
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The outer admission timeout covers both sequential 20 s inner reads.
    #[test]
    fn owner_incident_timeout_covers_inner_reads() {
        assert_eq!(OWNER_INCIDENT_TIMEOUT, Duration::from_secs(45));
    }

    #[test]
    fn a_running_writer_without_a_role_holds_its_item_and_a_review_does_not() {
        for (role, held) in [
            (json!(null), true),
            (json!("implement"), true),
            (json!("review"), false),
        ] {
            let state = tempfile::tempdir().unwrap();
            let run = state.path().join("runs/run-a");
            std::fs::create_dir_all(&run).unwrap();
            let record = json!({"run_id":"run-a","run_kind":"native-codex","role":role,
                "status":"running","item_key":"demo:A"});
            std::fs::write(run.join("record.json"), record.to_string()).unwrap();
            let answer = check_scope(state.path(), &json!({}), &["demo:A".into()]);
            let code = answer.err().map(|refusal| refusal.code);
            assert_eq!(code, held.then_some("duplicate_batch"), "{record}");
        }
    }
}
