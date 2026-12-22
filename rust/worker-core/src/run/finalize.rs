use super::{
    activity::strip_ansi,
    capture::Capture,
    group::StopOutcome,
    record::{RunRecord, Status},
    supervise::{FinishHook, RunSpec},
};
use serde_json::{json, Value};
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
pub fn save(record: &RunRecord) -> bool {
    if record.save().is_ok() {
        true
    } else {
        eprintln!("run record save failed");
        false
    }
}
pub fn output(record: &mut RunRecord, capture: &Capture, final_output: bool) -> u64 {
    let s = capture.snapshot();
    record.set(
        "stdout_tail",
        json!(if final_output {
            s.stdout_final
        } else {
            s.stdout_recent
        }),
    );
    record.set(
        "stderr_tail",
        json!(if final_output {
            s.stderr_final
        } else {
            s.stderr_recent
        }),
    );
    record.set("last_activity_ts", json!(s.last_activity_ts));
    for e in capture.take_events() {
        let _ = record.push_event(e);
    }
    s.seq
}
pub fn finish(
    record: &mut RunRecord,
    hook: &mut Option<FinishHook>,
    code: i32,
    cancelled: bool,
    stop: StopOutcome,
    capture: Option<&Capture>,
) -> Option<RunSpec> {
    if let Some(c) = capture {
        output(record, c, true);
        if record.get("role").and_then(Value::as_str) == Some("review")
            && record
                .get("attempts")
                .and_then(Value::as_array)
                .and_then(|attempts| attempts.last())
                .is_some_and(|attempt| crate::review_split::native_sol_review(&attempt["leg"]))
        {
            record.set("codex_session_id", json!(c.codex_session_id()));
        }
    }
    let mut code = code;
    let wall_timeout = record.get("review_timeout").is_some_and(Value::is_object);
    if !cancelled
        && !wall_timeout
        && matches!(stop, StopOutcome::Empty)
        && record.get("role").and_then(|v| v.as_str()) == Some("review")
    {
        if let Some(reason) = super::review_quota::reason(
            record
                .get("stdout_tail")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            record
                .get("stderr_tail")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        ) {
            record.set("reason", json!(reason));
            code = 7;
        }
    }
    let mut status = match stop {
        StopOutcome::Survivors(mut pids) => {
            pids.sort_unstable();
            if code == 0 {
                code = 1;
            }
            record.set("reason", json!("kill_incomplete"));
            record.set("survivors", json!(pids));
            let _ = record.push_event(json!({"event":"kill_incomplete", "survivors":pids}));
            Status::Failed
        }
        StopOutcome::Empty if cancelled => {
            code = 1;
            record.set("reason", json!("cancelled"));
            Status::Cancelled
        }
        StopOutcome::Empty if wall_timeout => Status::Timeout,
        StopOutcome::Empty if code == 0 => Status::Completed,
        StopOutcome::Empty
            if record.get("reason").and_then(serde_json::Value::as_str)
                == Some(super::review_silence::FIRST_OUTPUT_TIMEOUT) =>
        {
            Status::Stalled
        }
        _ => {
            if record.get("reason").is_none_or(serde_json::Value::is_null) {
                let text = strip_ansi(
                    record
                        .get("stderr_tail")
                        .and_then(|v| v.as_str())
                        .unwrap_or(""),
                );
                let first = text
                    .lines()
                    .map(str::trim)
                    .find(|s| !s.is_empty())
                    .map(|s| s.chars().take(300).collect::<String>());
                record.set(
                    "reason",
                    json!(first
                        .clone()
                        .unwrap_or_else(|| format!("harness exit {code}"))),
                );
                record.set(
                    "error",
                    json!(first.unwrap_or_else(|| format!("harness exit code {code}"))),
                );
            }
            Status::Failed
        }
    };
    record.set("exit_code", json!(code));
    if let Some(h) = hook.take() {
        match catch_unwind(AssertUnwindSafe(|| h.run(record, status))) {
            Ok(Some(next))
                if !cancelled
                    && record.get("survivors").is_none()
                    && !record.path().with_file_name("cancelled").exists() =>
            {
                record.set("exit_code", serde_json::Value::Null);
                return Some(next);
            }
            Err(_) => {
                let _ = record.push_event(json!({"event":"finish_hook_failed"}));
            }
            _ => {}
        }
    }
    if record.get("survivors").is_none() && record.path().with_file_name("cancelled").exists() {
        status = Status::Cancelled;
        record.set("reason", json!("cancelled"));
        record.set("exit_code", json!(1));
    }
    #[cfg(windows)]
    if acl_cleanup_safe(record.get("survivors")) {
        if let Some(cwd) = record.get("cwd").and_then(serde_json::Value::as_str) {
            if let Err(error) =
                crate::work_copies::restore_managed_cache_acl(std::path::Path::new(cwd))
            {
                let _ = record.push_event(
                    json!({"event":"work_copy_acl_reset_failed","reason":error.to_string()}),
                );
            }
        }
    }
    let _ = record.transition(status, now());
    for attempt in 0..3 {
        if save(record) {
            break;
        }
        if attempt < 2 {
            thread::sleep(Duration::from_millis(100));
        }
    }
    None
}

/// Reset managed ACLs only when the record identifies no remaining processes.
#[cfg(any(test, windows))]
fn acl_cleanup_safe(survivors: Option<&serde_json::Value>) -> bool {
    survivors.is_none_or(|value| value.is_null() || value.as_array().is_some_and(Vec::is_empty))
}

#[cfg(test)]
#[test]
fn round_two_acl_cleanup_accepts_empty_survivor_records() {
    for value in [None, Some(json!(null)), Some(json!([]))] {
        assert!(acl_cleanup_safe(value.as_ref()));
    }
    assert!(!acl_cleanup_safe(Some(&json!([123]))));
}
