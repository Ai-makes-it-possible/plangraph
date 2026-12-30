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

#[test]
fn native_writer_legacy_keeps_the_first_quota_diagnostic() {
    let message = "Error: You've hit your usage limit. Try again at Jan 2nd, 2099 8:24 PM.";
    for first in [
        message.to_owned(),
        serde_json::json!({"type":"error", "message":message}).to_string(),
    ] {
        let output = format!(
            "{first}\n{{\"type\":\"turn.started\"}}\n{}\n",
            serde_json::json!({"type":"turn.failed", "error":{"message":"You've hit your usage limit."}})
        );
        let result = turn_result_at(
            output.as_bytes(),
            ExitStatus::from_raw(256),
            None,
            None::<fn(u64) -> i64>,
        );
        let Err(Failure::Quota {
            limit,
            interruption: None,
        }) = result
        else {
            panic!("{result:?}");
        };
        assert_eq!(
            limit,
            crate::native_writer::quota::classify(message).unwrap()
        );
    }
}

#[test]
fn native_writer_legacy_accepts_the_route_codex_error_prefix() {
    let message = "Error: You've hit your usage limit. Try again later.";
    let result = turn_result_at(
        message.as_bytes(),
        ExitStatus::from_raw(256),
        None,
        None::<fn(u64) -> i64>,
    );
    assert!(matches!(
        result,
        Err(Failure::Quota {
            interruption: None,
            ..
        })
    ));
}

#[test]
fn native_writer_terminal_reset_survives_a_long_message_and_same_minute() {
    use chrono::{Local, TimeZone};
    let observed = Local
        .with_ymd_and_hms(2025, 12, 31, 12, 5, 20)
        .single()
        .unwrap();
    let message = format!(
        "You've hit your usage limit. {} Try again at 12:05 PM.",
        "x".repeat(350)
    );
    let diagnostic = "You've hit your usage limit. Try again at Jan 2nd, 2099 8:24 PM.";
    let output = format!(
        "{}\n{}\n{}\n{}\n",
        serde_json::json!({"type":"thread.started", "thread_id":"01234567-89ab-4cde-8f01-0123456789ab"}),
        serde_json::json!({"type":"turn.started"}),
        serde_json::json!({"type":"error", "message":diagnostic}),
        serde_json::json!({"type":"turn.failed", "error":{"message":message}})
    );
    let result = turn_result_at(
        output.as_bytes(),
        ExitStatus::from_raw(256),
        None,
        Some(|_| observed.timestamp()),
    );
    let Err(Failure::Quota {
        interruption: Some(stop),
        limit,
    }) = result
    else {
        panic!("{result:?}");
    };
    assert_eq!(stop.retry_at, observed.timestamp());
    assert_eq!(
        limit,
        crate::native_writer::quota::classify(diagnostic).unwrap()
    );
}
