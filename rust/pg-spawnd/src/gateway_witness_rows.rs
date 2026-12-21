//! Decode response-side model identity and termination from gateway rows.
use super::{Binding, Fetch};
use serde_json::Value;

/// Normalize the gateway's provider slugs for the supported OpenCode transports.
fn provider_name(name: &str) -> &str {
    match name {
        "xiaomi-mimo" => "mimo",
        "zen" | "opencode-zen" => "opencode",
        name => name,
    }
}

/// Decode an exact provider/model id from a qualified model or the dedicated provider field.
pub(super) fn normalized_model(model: &str, provider: &str) -> Option<String> {
    let (prefix, name) = model
        .trim()
        .split_once('/')
        .unwrap_or((provider.trim(), model.trim()));
    let prefix = provider_name(prefix);
    let name = name
        .strip_prefix("cx-")
        .filter(|_| name.starts_with("cx-gpt-"))
        .unwrap_or(name);
    let valid = |value: &str| {
        !value.is_empty()
            && value.len() <= 160
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    };
    if !valid(prefix)
        || !valid(name)
        || (!provider.is_empty() && provider_name(provider.trim()) != prefix)
    {
        return None;
    }
    Some(format!("{prefix}/{name}"))
}

/// Interpret a numeric call-log field with either JSON wire spelling.
fn integer(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

/// Recover model identity from successful rows for this exact attempt.
pub(super) fn served_model(row: &Value, tag: &str) -> Option<String> {
    if row["sessionTag"] != tag
        || !integer(&row["status"]).is_some_and(|code| (200..300).contains(&code))
    {
        return None;
    }
    normalized_model(
        row["model"].as_str()?,
        row["provider"].as_str().unwrap_or(""),
    )
}

/// Read the gateway timestamp in milliseconds for ordering tagged rows.
fn row_time(row: &Value) -> i64 {
    let Some(value) = ["createdAt", "created_at", "timestamp"]
        .iter()
        .find_map(|key| row.get(key).filter(|v| !v.is_null()))
    else {
        return 0;
    };
    if let Some(number) = value.as_f64() {
        return (if number > 1e11 {
            number
        } else {
            number * 1000.0
        }) as i64;
    }
    value
        .as_str()
        .and_then(|text| {
            chrono::DateTime::parse_from_rfc3339(text)
                .ok()
                .map(|time| time.timestamp_millis())
                .or_else(|| {
                    chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f")
                        .ok()
                        .map(|time| time.and_utc().timestamp_millis())
                })
        })
        .unwrap_or(0)
}

/// Keep the provider's structured stop reason without persisting arbitrary response fields.
fn finish_reason(row: &Value) -> Option<String> {
    ["finishReason", "finish_reason", "stop_reason"]
        .iter()
        .find_map(|key| {
            row[key]
                .as_str()
                .filter(|reason| {
                    matches!(
                        *reason,
                        "stop"
                            | "end_turn"
                            | "length"
                            | "max_tokens"
                            | "tool-calls"
                            | "tool_calls"
                            | "content_filter"
                            | "refusal"
                            | "error"
                            | "stop_sequence"
                    )
                })
                .map(str::to_owned)
        })
}

/// Select the latest tagged row by timestamp, then row id and input order.
pub(super) fn latest_tagged_row<'a>(rows: &'a [Value], tag: &str) -> Option<&'a Value> {
    rows.iter()
        .enumerate()
        .filter(|(_, row)| row["sessionTag"] == tag)
        .max_by_key(|(index, row)| (row_time(row), integer(&row["id"]).unwrap_or(0), *index))
        .map(|(_, row)| row)
}

/// Read a matching detail row only when the latest successful row omits its stop reason.
pub(super) fn finish_from_log(binding: &Binding, row: &Value, fetch: Fetch) -> Option<String> {
    finish_reason(row).or_else(|| {
        let id = &row["id"];
        let segment = id
            .as_str()
            .map(str::to_owned)
            .or_else(|| id.as_i64().map(|id| id.to_string()))?;
        if segment.is_empty()
            || segment.len() > 64
            || !segment
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
        {
            return None;
        }
        let mut url = binding.call_logs.clone();
        url.path_segments_mut().ok()?.push(&segment);
        let detail = fetch(&url).ok()?;
        if detail["id"] != *id
            || served_model(&detail, &binding.tag).as_deref() != Some(&binding.requested)
        {
            return None;
        }
        let body = &detail["responseBody"];
        match body["choices"].as_array().map(Vec::as_slice) {
            Some([choice]) => finish_reason(choice),
            _ => finish_reason(body),
        }
    })
}
