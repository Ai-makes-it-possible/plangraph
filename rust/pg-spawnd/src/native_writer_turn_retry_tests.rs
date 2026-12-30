use super::*;
use std::{os::unix::process::ExitStatusExt, process::ExitStatus};

#[test]
fn native_writer_ordinary_failure_quoting_quota_is_not_an_allowance_stop() {
    let log = concat!(
        "{\"type\":\"thread.started\",\"thread_id\":\"fixture\"}\n",
        "{\"type\":\"turn.started\"}\n",
        "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"You've hit your usage limit.\"}}\n",
        "{\"type\":\"turn.failed\",\"error\":{\"message\":\"fixture refusal quoted: You've hit your usage limit.\"}}\n",
    );
    let result = turn_result(log.as_bytes(), ExitStatus::from_raw(1 << 8), None);
    assert_eq!(
        result.unwrap_err().to_string(),
        "codex failed: exit status: 1"
    );
}
