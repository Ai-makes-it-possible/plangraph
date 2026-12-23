//! The client of the Keeper's spec gate (PLAN-CLAIM-GATE): the claim to write a spec and the
//! report of the recorded claims, for `plangraph spec`.

use serde_json::Value;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::Write,
    process::{Command, Stdio},
    time::Duration,
};

/// The wait for the report.
const TIMEOUT: Duration = Duration::from_secs(10);
/// The claim budget of a Keeper that names none, and the margin for the write after it.
const CLAIM_BUDGET_S: f64 = 30.0;
const CLAIM_MARGIN_S: f64 = 15.0;

/// POST `body` to the gate of the Keeper that `PG_URL` of `settings` names. A claim for spec
/// work waits as long as any claim does.
pub fn call(settings: impl Fn(&str) -> Option<OsString>, body: &Value) -> Result<Value, String> {
    let url = settings("PG_URL")
        .and_then(|url| url.into_string().ok())
        .ok_or("PG_URL unset")?;
    let url = url.trim_end_matches('/');
    let token = settings("PG_TOKEN_FILE").ok_or("PG_TOKEN_FILE unset")?;
    let limit = time_limit(body, || {
        request(&token, &[], &format!("{url}/v1/health"), TIMEOUT).ok()
    });
    let body = body.to_string();
    let args = [
        "--fail-with-body",
        "--header",
        "Content-Type: application/json",
        "--data-raw",
        &body,
    ];
    request(
        &token,
        &args,
        &format!("{url}/v1/spec_gate?fmt=json"),
        limit,
    )
}

/// The client's wait for `body`: a claim takes the claim budget the Keeper's health names.
fn time_limit(body: &Value, health: impl FnOnce() -> Option<Value>) -> Duration {
    if body.get("claim_for_spec").is_none() {
        return TIMEOUT;
    }
    let budget = health()
        .and_then(|health| health["claim_preflight_s"].as_f64())
        .filter(|seconds| *seconds > 0.0)
        .unwrap_or(CLAIM_BUDGET_S);
    Duration::from_secs_f64(budget.min(86_400.0) + CLAIM_MARGIN_S)
}

/// One Keeper request with `curl`, the authorization header carried on stdin. The error is the
/// Keeper's own message where the reply holds one.
fn request(
    token_file: &OsStr,
    args: &[&str],
    endpoint: &str,
    timeout: Duration,
) -> Result<Value, String> {
    let token = fs::read_to_string(token_file).map_err(|_| "keeper token file unreadable")?;
    let token = token.trim();
    if token.is_empty()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.=+/".contains(&b))
    {
        return Err("invalid keeper token".into());
    }
    let mut child = Command::new("curl")
        .args(["-q", "--silent", "--max-time"])
        .arg(format!("{:.3}", timeout.as_secs_f64()))
        .args(["--proto", "=http,https", "--globoff", "--config", "-"])
        .args(args)
        .arg("--")
        .arg(endpoint)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "cannot execute curl")?;
    child
        .stdin
        .take()
        .ok_or("curl stdin unavailable")?
        .write_all(format!("header = \"Authorization: Bearer {token}\"\n").as_bytes())
        .map_err(|_| "keeper request failed")?;
    let out = child
        .wait_with_output()
        .map_err(|_| "keeper request failed")?;
    let reply = serde_json::from_slice::<Value>(&out.stdout);
    if !out.status.success() {
        let message = reply.ok().and_then(|reply| {
            reply["msg"]
                .as_str()
                .map(|message| format!("keeper refused: {message}"))
        });
        return Err(message.unwrap_or_else(|| "keeper unreachable".into()));
    }
    reply.map_err(|_| "keeper returned invalid JSON".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_claim_for_spec_waits_the_claim_budget_and_the_report_ten_seconds() {
        let claim = json!({"claim_for_spec":"demo:A"});
        let named = || Some(json!({"claim_preflight_s": 60}));
        assert_eq!(time_limit(&claim, named), Duration::from_secs(75));
        assert_eq!(time_limit(&claim, || None), Duration::from_secs(45));
        assert_eq!(
            time_limit(&json!({"report_hours":24}), named),
            Duration::from_secs(10)
        );
    }
}
