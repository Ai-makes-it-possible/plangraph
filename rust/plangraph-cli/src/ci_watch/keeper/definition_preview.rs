use super::{Http, Result};
use serde_json::{json, Value};

impl Http {
    /// Preview definitions while requiring the Keeper to bypass write dispatch.
    pub(crate) fn check_items(&self, items: &[Value]) -> Result<Value> {
        let mut response = self
            .agent
            .post(format!("{}/v1/create_items?fmt=json", self.base))
            .header("Authorization", format!("Bearer {}", self.token))
            // Preview-aware versions bypass idempotency handling. A normal write
            // rejects this header, even if create_items becomes retryable.
            .header("Idempotency-Key", "define preview")
            .config()
            .http_status_as_error(false)
            .build()
            .send_json(serde_json::json!({"items": items, "check": true}))
            .map_err(|_| "keeper define check request failed")?;
        let status = response.status();
        let answer: Value = response
            .body_mut()
            .read_json()
            .map_err(|_| format!("invalid keeper define check response (HTTP {status})"))?;
        if !status.is_success() {
            return Err(match (answer["error"].as_str(), answer["msg"].as_str()) {
                (
                    Some("validation"),
                    Some("idempotency key is unsupported for this write verb"),
                ) => "keeper does not support definition previews; sync the Keeper release".into(),
                (Some(code), Some(message)) => format!("{code}: {message}"),
                _ => format!("keeper define check returned HTTP {status}"),
            });
        }
        let checked: Vec<String> = serde_json::from_value(answer["checked"].clone())
            .map_err(|_| "keeper define check response missing checked items")?;
        let mut preview = json!({"checked": checked});
        if let Some(notices) = answer.get("spec_notices").filter(|value| value.is_array()) {
            preview["spec_notices"] = notices.clone();
        }
        Ok(preview)
    }
}
