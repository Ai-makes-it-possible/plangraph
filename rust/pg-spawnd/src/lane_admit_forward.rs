//! Send the last batch placement hop with the detached caller's deadline and run identity.
use serde_json::{json, Value};
use std::{
    io::Write,
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(super) use crate::adapter::BATCH_ADAPTER_UNTIL as UNTIL;
pub(super) const RUN_ID: &str = "PG_SPAWND_BATCH_RUN_ID";

/// Translate the wire cutoff once per hop, leaving time for its acknowledgement to travel.
pub(super) fn remaining(until: f64, margin: Duration) -> Duration {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    Duration::try_from_secs_f64((until - now).clamp(0.0, 180.0))
        .unwrap_or_default()
        .saturating_sub(margin)
}

/// Forward a launch or dispose of its staging files without delaying the caller's receipt.
pub(super) fn execute(request: &Value, out: &mut dyn Write) -> Result<(), String> {
    let text = |key: &str| {
        request[key]
            .as_str()
            .ok_or("invalid forwarded batch request")
    };
    let mut ssh = Command::new("ssh");
    ssh.args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=5",
        "--",
        text("alias")?,
        text("command")?,
    ]);
    let body = request["body"].as_str();
    let step = &request["step"];
    let Some(begin) = step["receipt"]["begin"].as_str() else {
        return crate::adapter::run_command_input(ssh, Duration::from_secs(2), body)
            .map_err(|error| error.into_error_data().message.into_owned())
            .and_then(|(code, _, _)| {
                if code == 0 {
                    Ok(())
                } else {
                    Err("remote staging cleanup failed".into())
                }
            });
    };
    let end = step["receipt"]["end"]
        .as_str()
        .ok_or("missing batch receipt boundary")?;
    let run = step["env"][RUN_ID]
        .as_str()
        .filter(|run| pg_worker_core::run::record::valid_run_id(run))
        .ok_or("missing forwarded run id")?;
    let until: f64 = step["env"][UNTIL]
        .as_str()
        .and_then(|until| until.parse().ok())
        .ok_or("missing forwarded admission deadline")?;
    // The parent still has to read the receipt, dispose of staging and save the origin copy.
    let budget = remaining(until, Duration::from_secs(8));
    forward_with(out, begin, end, run, budget, || {
        crate::adapter::run_command_input(ssh, budget, body)
    })
}

/// Keep an uncertain attempt addressable by the identity that was sent to the destination.
fn forward_with(
    out: &mut dyn Write,
    begin: &str,
    end: &str,
    run: &str,
    budget: Duration,
    hop: impl FnOnce() -> Result<(i32, Vec<u8>, String), crate::errors::ToolError>,
) -> Result<(), String> {
    let row = if budget <= Duration::from_secs(5) {
        json!({"run_id":run,"status":"refused","reason":"base_admission_timeout"})
    } else {
        if let Ok((_, bytes, _)) = hop() {
            if valid_receipt(&String::from_utf8_lossy(&bytes), begin, end) {
                return out.write_all(&bytes).map_err(|error| error.to_string());
            }
        }
        json!({"run_id":run,"run_kind":"native-codex","status":"unknown","receipt_outstanding":true,"batch_registration_receipt":true,
            "acknowledged_unknown":true,"reason":"remote_launch_uncertain"})
    };
    writeln!(out, "{begin}\n{row}\n{end}").map_err(|error| error.to_string())
}

/// Check the same unambiguous line boundaries expected by the Python receipt reader.
fn valid_receipt(text: &str, begin: &str, end: &str) -> bool {
    let lines = text.lines().collect::<Vec<_>>();
    let unique = |marker: &str| {
        let mut matches = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| **line == marker);
        let index = matches.next()?.0;
        matches.next().is_none().then_some(index)
    };
    unique(begin).zip(unique(end)).is_some_and(|(first, last)| {
        first < last
            && serde_json::from_str::<Value>(&lines[first + 1..last].join("\n")).is_ok_and(
                |record| {
                    record["run_id"]
                        .as_str()
                        .is_some_and(pg_worker_core::run::record::valid_run_id)
                },
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Staging that spent the deadline never sends the writer launch.
    #[test]
    fn an_elapsed_forward_deadline_does_not_contact_the_target() {
        let mut output = Vec::new();
        forward_with(
            &mut output,
            "BEGIN",
            "END",
            "run-fixture",
            Duration::ZERO,
            || panic!("an expired launch reached SSH"),
        )
        .unwrap();
        assert!(String::from_utf8(output)
            .unwrap()
            .contains("\"status\":\"refused\""));
    }

    /// A missing reply keeps the run ID sent in the request.
    #[test]
    fn an_unreadable_forward_receipt_keeps_the_target_identity() {
        let mut output = Vec::new();
        forward_with(
            &mut output,
            "BEGIN",
            "END",
            "run-fixture",
            Duration::from_secs(10),
            || Ok((255, b"BEGIN\n".to_vec(), String::new())),
        )
        .unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(valid_receipt(&output, "BEGIN", "END"));
        let row: Value = serde_json::from_str(output.lines().nth(1).unwrap()).unwrap();
        assert_eq!(row["run_id"], "run-fixture");
        assert_eq!(row["receipt_outstanding"], true);
    }
}
