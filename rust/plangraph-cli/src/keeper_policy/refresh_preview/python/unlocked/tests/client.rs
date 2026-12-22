//! The HTTP client of the fixture: no proxy, so every request reaches the local Keeper.
use serde_json::Value;
use std::time::Duration;

pub(super) fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into()
}

pub(super) fn post(
    url: &str,
    token: &str,
    verb: &str,
    body: &Value,
    idempotency: Option<&str>,
) -> (u16, Value) {
    let mut request = agent()
        .post(format!("{url}/v1/{verb}"))
        .header("Authorization", format!("Bearer {token}"));
    if let Some(key) = idempotency {
        request = request.header("Idempotency-Key", key);
    }
    answer(request.send_json(body).unwrap())
}

pub(super) fn answer(mut response: ureq::http::Response<ureq::Body>) -> (u16, Value) {
    let text = response.body_mut().read_to_string().unwrap();
    let body = match text.is_empty() {
        true => Value::Null,
        false => serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}")),
    };
    (response.status().as_u16(), body)
}

/// The calls among `calls` whose git subcommand is `fetch`, however it was spelled.
pub(super) fn fetches(calls: &[String]) -> usize {
    calls
        .iter()
        .filter(|call| call.starts_with("fetch\t"))
        .count()
}
