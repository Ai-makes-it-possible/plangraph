use super::*;
use std::{os::unix::process::ExitStatusExt, process::ExitStatus};

pub(super) fn turn_result(
    log: &[u8],
    status: ExitStatus,
    session: Option<&str>,
) -> Result<String, Failure> {
    turn_result_at(
        log,
        status,
        session,
        Some(|_| chrono::Utc::now().timestamp()),
    )
}

#[test]
fn native_writer_quota_diagnostics_after_turn_start_do_not_authorize_resume() {
    let quota = "You've hit your usage limit. Try again at Jan 1st, 2099 8:24 PM.";
    for diagnostic in [
        quota.to_owned(),
        serde_json::json!({"type":"error", "message":quota}).to_string(),
    ] {
        let log = format!("{{\"type\":\"turn.started\"}}\n{diagnostic}\n");
        assert!(matches!(
            turn_result(log.as_bytes(), ExitStatus::from_raw(256), None),
            Err(Failure::Quota {
                interruption: None,
                ..
            })
        ));
        assert!(matches!(
            turn_result_at(
                log.as_bytes(),
                ExitStatus::from_raw(256),
                None,
                None::<fn(u64) -> i64>
            ),
            Err(Failure::Quota {
                interruption: None,
                ..
            })
        ));
    }
}

#[test]
fn native_writer_ordinary_failure_quoting_quota_is_not_an_allowance_stop() {
    let log = concat!(
        "{\"type\":\"thread.started\",\"thread_id\":\"fixture\"}\n",
        "{\"type\":\"turn.started\"}\n",
        "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"You've hit your usage limit.\"}}\n",
        "{\"type\":\"turn.failed\",\"error\":{\"message\":\"fixture refusal quoted: You've hit your usage limit.\"}}\n",
    );
    let result = turn_result(log.as_bytes(), ExitStatus::from_raw(1 << 8), None);
    assert_eq!(result.unwrap_err().reason(), "codex failed: exit status: 1");
}
