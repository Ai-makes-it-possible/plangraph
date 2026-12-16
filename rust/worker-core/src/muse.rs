//! Muse Code headless terminal events and stable refusal categories.
use serde_json::Value;

/// Return the terminal frame; prompt echoes, tool results and text deltas carry no verdict.
fn terminal(log: &str) -> Option<Value> {
    for line in log.lines().rev() {
        match serde_json::from_str::<Value>(line) {
            Ok(frame)
                if frame["payload_type"]
                    .as_str()
                    .is_some_and(|kind| kind.starts_with("run.terminal.")) =>
            {
                return Some(frame);
            }
            Err(_) if line.contains("\"run.terminal.") => return None,
            _ => {}
        }
    }
    None
}

/// Extract the final answer only from a completed Muse run.
pub fn answer(log: &str) -> Option<String> {
    let frame = terminal(log)?;
    (frame["payload_type"] == "run.terminal.completed"
        && frame["payload"]["terminal"] == "completed")
        .then(|| {
            frame["payload"]["text"]
                .as_str()
                .filter(|text| !text.trim().is_empty())
                .map(str::to_owned)
        })
        .flatten()
}

/// Classify a failed terminal or stderr without copying provider diagnostics into records.
pub fn refusal(stdout: &str, stderr: &str) -> Option<&'static str> {
    let frame = terminal(stdout);
    let payload = frame
        .as_ref()
        .filter(|frame| frame["payload_type"] != "run.terminal.completed")
        .map(|frame| frame["payload"].to_string())
        .unwrap_or_default();
    let diagnostics = format!("{stderr}\n{payload}").to_ascii_lowercase();
    if [
        "429",
        "rate limit",
        "usage limit",
        "quota exhausted",
        "too many requests",
    ]
    .iter()
    .any(|marker| diagnostics.contains(marker))
    {
        Some("muse_usage_limit")
    } else if [
        "401",
        "403",
        "unauthorized",
        "authentication",
        "invalid api key",
        "not signed in",
    ]
    .iter()
    .any(|marker| diagnostics.contains(marker))
    {
        Some("muse_auth_required")
    } else if diagnostics.contains("timed out") || diagnostics.contains("timeout") {
        Some("muse_timeout")
    } else {
        frame
            .filter(|frame| frame["payload_type"] != "run.terminal.completed")
            .map(|_| "muse_terminal_failure")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muse_refusals_read_provider_errors_and_ignore_verdict_prose() {
        assert_eq!(
            refusal("", "muse: request failed: HTTP 401 Unauthorized"),
            Some("muse_auth_required")
        );
        let limit = r#"{"payload_type":"run.terminal.failed","payload":{"terminal":"failed","reason":"HTTP 429"}}"#;
        assert_eq!(
            refusal(limit, "workspace is untrusted"),
            Some("muse_usage_limit")
        );
        let verdict = r#"{"payload_type":"run.terminal.completed","payload":{"terminal":"completed","text":"The 401 error is fixed.\nVERDICT: PASS"}}"#;
        assert_eq!(refusal(verdict, ""), None);
        assert_eq!(
            answer(&format!(
                "{verdict}\n{{\"payload_type\":\"run.terminal.failed\""
            )),
            None
        );
    }
}
