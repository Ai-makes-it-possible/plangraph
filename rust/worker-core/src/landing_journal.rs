//! Normalize journal transport frames before they reach Keeper.

use serde_json::{json, Value};

pub const FIFO_OWNER_PREFIX: &str = "pg-fifo:";

/// Preserve ordinary journal requests and bind a native landing ticket to its owner.
pub fn bind_lease(body: &mut Value) -> Result<bool, &'static str> {
    let Some(context) = body["repo"].as_object() else {
        return Ok(false);
    };
    let repo = context
        .get("repo")
        .and_then(Value::as_str)
        .ok_or("lease context missing repo")?
        .to_owned();
    if body["action"] == "acquire" {
        let ticket = context
            .get("ticket")
            .filter(|ticket| ticket.is_object())
            .ok_or("lease context missing ticket")?;
        let owner = body["owner"]
            .as_str()
            .ok_or("lease context missing owner")?;
        let envelope = json!({"owner":owner,"ticket":ticket});
        body["owner"] = json!(format!("{FIFO_OWNER_PREFIX}{envelope}"));
    }
    body["repo"] = json!(repo);
    Ok(true)
}
