//! The question of every writer start outside a claim: may these items start? The Keeper answers,
//! counts and applies the project's mode (PLAN-CLAIM-GATE); this is the one call to it.

use serde_json::{json, Value};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::Write,
    process::{Command, Stdio},
    time::Duration,
};

/// Leaves room for the lane guard inside the launch boundary's 60-second limit.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Ask for a writer start of `keys` on `path`; `Err` is the refusal of the Keeper. A Keeper that
/// cannot answer (unreachable or without the gate) is `unknown` and the start goes on: the mode of
/// the project is known to the Keeper alone. Without `PG_URL` there is no Keeper to ask, which the
/// lane guard reports.
pub fn admit(keys: &[String], path: &str) -> Result<(), String> {
    if keys.is_empty() || std::env::var_os("PG_URL").is_none() {
        return Ok(());
    }
    let env = |name: &str| std::env::var_os(name);
    match call(env, &json!({"keys": keys, "path": path})) {
        Ok(reply) => {
            let notices = reply["notices"].as_array().into_iter().flatten();
            for notice in notices.filter_map(Value::as_str) {
                eprintln!("spec gate notice: {notice}");
            }
            reply["refused"]
                .as_str()
                .map_or(Ok(()), |refused| Err(refused.to_owned()))
        }
        Err(why) => {
            eprintln!("spec gate: unknown ({why}); the start goes on");
            Ok(())
        }
    }
}

/// POST `body` to the gate of the Keeper that `PG_URL` of `env` names.
pub fn call(env: impl Fn(&str) -> Option<OsString>, body: &Value) -> Result<Value, String> {
    let url = env("PG_URL")
        .and_then(|url| url.into_string().ok())
        .ok_or("PG_URL unset")?;
    let token = env("PG_TOKEN_FILE").ok_or("PG_TOKEN_FILE unset")?;
    let body = body.to_string();
    let args = [
        "--fail-with-body",
        "--header",
        "Content-Type: application/json",
        "--data-raw",
        &body,
    ];
    let endpoint = format!("{}/v1/spec_gate?fmt=json", url.trim_end_matches('/'));
    request(&token, &args, &endpoint, TIMEOUT)
}

/// One Keeper request with `curl`, the authorization header carried on stdin. The error is the
/// Keeper's own message where the reply holds one.
pub fn request(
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
