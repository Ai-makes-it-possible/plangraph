//! Persist a routing line once and retry it under the same receiver id.
use super::{parameter, report_key, save, Ports, ToolError};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(crate) const TOO_LARGE: &str = "replan_bus_too_large";
const TEXT_MAX: usize = 2000;
// The wire cap is 4096 bytes. Half covers the signed envelope, including escaped identifiers.
const JSON_TEXT_MAX: usize = 2048;

/// Save the first prelaunch failure separately from the eventual plan report.
pub(super) fn save_prelaunch_notice(
    path: &Path,
    job: &mut Value,
    error: &ToolError,
) -> Result<(), ToolError> {
    let message = error.clone().into_error_data().message;
    let text = pg_worker_core::redact::redacted_tail(&message, 4, 1024);
    let line = format!(
        "Planner for {} PR {} could not start and will retry. {text}",
        job["item"].as_str().unwrap_or(""),
        job["pr"].as_str().unwrap_or("")
    );
    job["plan_notice"] = json!(bounded(&line, path));
    save(path, job)
}

/// Deliver one idempotent notice without blocking the next planning attempt.
pub(super) fn try_prelaunch_notice(path: &Path, job: &mut Value, ports: &dyn Ports) {
    if job["plan"].is_null()
        && job["plan_run"].is_null()
        && job["report"] == "pending"
        && job["plan_exhausted"] != true
        && job["plan_submission_pending"] != true
    {
        try_notice(
            path,
            job,
            ports,
            "plan_notice",
            "plan_notice_sent",
            "replan-prelaunch",
        );
    }
}

/// Save an operator notice when a planner receipt can no longer be recovered automatically.
pub(super) fn save_block_notice(
    path: &Path,
    job: &mut Value,
    reason: &str,
) -> Result<(), ToolError> {
    let reason = pg_worker_core::redact::redacted_tail(reason, 4, 1024);
    let line = format!(
        "Planner for {} PR {} needs operator attention. {reason}",
        job["item"].as_str().unwrap_or(""),
        job["pr"].as_str().unwrap_or("")
    );
    job["plan_block_notice"] = json!(bounded(&line, path));
    save(path, job)
}

/// Retry notification delivery under the same id without rerunning an unresolved planner.
pub(super) fn try_block_notice(path: &Path, job: &mut Value, ports: &dyn Ports) {
    try_notice(
        path,
        job,
        ports,
        "plan_block_notice",
        "plan_block_notice_sent",
        "replan-blocked",
    );
}

/// Deliver a saved notice once under its own deduplication id.
fn try_notice(path: &Path, job: &mut Value, ports: &dyn Ports, body: &str, sent: &str, kind: &str) {
    if let Some(line) = job[body].as_str().filter(|_| job[sent] != true) {
        let key = format!(
            "{:x}",
            Sha256::digest(format!("{kind}\n{}", report_key(job)))
        );
        if ports.send_routing(&key[..32], line).is_ok() {
            job[sent] = json!(true);
            let _ = save(path, job);
        }
    }
}

fn bounded(line: &str, path: &Path) -> String {
    let fits = |s: &str| {
        if s.chars().count() > TEXT_MAX {
            return false;
        }
        // Serde has already escaped quotes, backslashes and the ASCII control range.
        // Python additionally escapes DEL and non-ASCII as UTF-16 code units.
        let bytes: usize = json!(s)
            .to_string()
            .chars()
            .map(|c| if c >= '\u{7f}' { 6 * c.len_utf16() } else { 1 })
            .sum();
        bytes <= JSON_TEXT_MAX
    };
    if fits(line) {
        return line.to_owned();
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let suffix = format!(" ... (full text in replans/{name})");
    let positions: Vec<_> = line
        .char_indices()
        .take(TEXT_MAX + 1)
        .map(|(i, _)| i)
        .collect();
    let count = positions.partition_point(|&end| fits(&format!("{}{suffix}", &line[..end])));
    let end = positions[count.saturating_sub(1)];
    format!("{}{suffix}", &line[..end])
}

pub(super) fn deliver(
    path: &Path,
    job: &mut Value,
    ports: &dyn Ports,
    pending_line: Option<String>,
) -> Result<(), ToolError> {
    if let Some(line) = pending_line {
        job["report_line"] = json!(bounded(&line, path));
        job["report_full"] = json!(line);
        job["report"] = json!("sending");
        save(path, job)?;
    }
    let line = job["report_line"]
        .as_str()
        .filter(|line| !line.is_empty())
        .ok_or_else(|| parameter("replan_state_invalid: missing saved report line"))?;
    let key = report_key(job);
    if let Err(error) = ports.send_routing(&key, line) {
        // A legacy line may already have been delivered. Change it only on a definitive
        // size refusal, which happens before the receiver records its id.
        if !matches!(&error, ToolError::Refused { message, .. } if message.starts_with(TOO_LARGE)) {
            return Err(error);
        }
        let shorter = bounded(line, path);
        if shorter == line {
            return Err(error);
        }
        if job["report_full"].is_null() {
            job["report_full"] = json!(line);
        }
        job["report_line"] = json!(shorter);
        save(path, job)?;
        ports.send_routing(&key, &shorter)?;
    }
    job["report"] = json!("sent");
    save(path, job)
}
