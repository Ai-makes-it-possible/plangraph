//! Provider-shaped quota refusals; ordinary review prose cannot stop a run.
use regex::Regex;
use std::sync::LazyLock;
static QUOTA: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)^\s*(?:(?:error:\s*)?(?:RESOURCE_EXHAUSTED(?:\s*\(code \d{3}\):|:|\s*$)|HTTP 429\b)|(?:error:\s*)?(?:individual )?quota (?:reached|exceeded)|error:.*(?:rate limit|too many requests|quota (?:exhausted|refus)))"
).unwrap()
});

const GO_MONTHLY_LIMIT: &str = "OpenCode Go monthly usage limit reached";
const PREFIX: &str = "review_quota: ";

/// Identify a refusal recorded by the review quota scanner.
pub fn is_refusal(reason: &str) -> bool {
    reason.starts_with(PREFIX)
}

/// Identify the paid-plan cap from a normalized review refusal.
pub fn is_opencode_go_monthly_limit(reason: &str) -> bool {
    reason
        .strip_prefix(PREFIX)
        .is_some_and(|detail| detail.starts_with(GO_MONTHLY_LIMIT))
}

/// Recognize provider quota failures in captured review output.
pub fn reason(stdout: &str, stderr: &str) -> Option<String> {
    for line in stderr.split(['\r', '\n']).chain(stdout.split(['\r', '\n'])) {
        let text = super::activity::strip_ansi(line);
        if let Some(detail) = text
            .trim_start()
            .strip_prefix("Error: ")
            .filter(|detail| detail.starts_with(GO_MONTHLY_LIMIT))
        {
            return Some(format!("{PREFIX}{detail}"));
        }
        if QUOTA.is_match(&text) {
            return Some(format!("{PREFIX}{}", text.trim()));
        }
        if let Ok(event) = serde_json::from_str::<serde_json::Value>(&text) {
            let response = event
                .get("autoos_provider_response")
                .or_else(|| (event["type"] == "error").then(|| &event["error"]));
            if let Some(detail) = response
                .filter(|r| {
                    r["type"] == "provider.go-limit"
                        && matches!(r["status"].as_u64(), Some(402 | 429))
                })
                .and_then(|r| r["message"].as_str())
                .filter(|message| message.starts_with(GO_MONTHLY_LIMIT))
            {
                return Some(format!("{PREFIX}{detail}"));
            }
            if let Some(response) = response.filter(|r| r["status"] == 429) {
                return Some(format!(
                    "{PREFIX}HTTP 429: {}",
                    response
                        .get("body")
                        .or_else(|| response.get("message"))
                        .unwrap_or(&serde_json::Value::Null)
                ));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    /// OpenCode Go exposes the paid-plan cap as either a quota or a credit error.
    #[test]
    fn opencode_go_monthly_limit_is_a_quota_refusal() {
        let message = "OpenCode Go monthly usage limit reached. Switch to a free model, or turn on Extra Usage.";
        for status in [402, 429] {
            let event = serde_json::json!({"type":"error","error":{
                "type":"provider.go-limit", "status":status, "message":message,
            }});
            let refusal = reason(&event.to_string(), "").unwrap();
            assert!(refusal.contains(message), "{refusal}");
            assert!(is_opencode_go_monthly_limit(&refusal));
        }
        let transcript = serde_json::json!({"type":"text","part":{"text":message}});
        assert!(reason(&transcript.to_string(), "").is_none());
        assert!(reason("", &format!("Error: {message}")).is_some());
    }

    #[test]
    fn provider_errors_are_evidence_but_review_prose_is_not() {
        for text in [
            "RESOURCE_EXHAUSTED (code 429): Individual quota reached",
            "RESOURCE_EXHAUSTED: quota exhausted",
            "spinner\rRESOURCE_EXHAUSTED (code 429): Individual quota reached",
            "HTTP 429: Too Many Requests",
            "quota reached, resets in 46m",
            "Error: provider quota refusal",
            r#"{"autoos_provider_response":{"status":429,"body":"quota"}}"#,
            r#"{"type":"error","error":{"status":429,"message":"quota"}}"#,
        ] {
            assert!(reason(text, "").is_some(), "{text}");
            assert!(reason("", text).is_some(), "{text}");
        }
        for text in [
            "I tested HTTP 429: quota reached",
            "The RESOURCE_EXHAUSTED handling now works",
            r#"{"type":"assistant","message":"HTTP 429"}"#,
            "VERDICT: ACCEPT",
            "resource_exhausted was handled; rate limit resets in 5m",
        ] {
            assert!(reason(text, text).is_none(), "{text}");
        }
    }
}
