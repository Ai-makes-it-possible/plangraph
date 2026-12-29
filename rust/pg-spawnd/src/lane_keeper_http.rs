//! Use the lane Keeper's authenticated curl transport for claim reads and writes.
use pg_worker_core::host_command;
use serde_json::Value;
use std::{
    ffi::OsStr,
    fs,
    io::{Seek, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(super) enum ShowMode {
    Legacy,
    Bounded,
    LiveClaim,
    Scope,
}

/// Read a show response with the chosen admission transport.
pub(super) fn show_with(
    curl: Command,
    url: &str,
    token_file: &OsStr,
    key: &str,
    timeout: Duration,
    mode: ShowMode,
) -> Result<Value, String> {
    let key_field = format!("key={key}");
    let target = format!("{}/v1/show", url.trim_end_matches('/'));
    let args = [
        if matches!(mode, ShowMode::LiveClaim) {
            "--fail-with-body"
        } else {
            "--fail"
        },
        "--get",
        "--data-urlencode",
        &key_field,
        "--data-urlencode",
        "fmt=json",
        "--",
        &target,
    ];
    let response = match mode {
        ShowMode::Legacy => Response::Legacy,
        ShowMode::Bounded | ShowMode::LiveClaim => Response::Bounded,
        ShowMode::Scope => Response::Strict,
    };
    request(curl, token_file, &args, key, timeout, response)
}

pub(super) enum Response {
    Legacy,
    Bounded,
    Strict,
}

/// Run one curl request with the authorization header carried on stdin.
pub(super) fn request(
    mut command: Command,
    token_file: &OsStr,
    args: &[&str],
    key: &str,
    timeout: Duration,
    response: Response,
) -> Result<Value, String> {
    let bounded = !matches!(response, Response::Legacy);
    let token = fs::read_to_string(token_file).map_err(|_| "keeper token file unreadable")?;
    let token = token.trim();
    if token.is_empty()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.=+/".contains(&b))
    {
        return Err("invalid keeper token".into());
    }
    if bounded && timeout < Duration::from_millis(1) {
        return Err(format!("keeper request timed out for {key}"));
    }
    command.arg("-q");
    if matches!(response, Response::Strict) {
        command.args(["--write-out", "%{http_code}"]);
    }
    command
        .args([
            "--silent",
            "--max-time",
            &format!("{:.3}", timeout.as_secs_f64()),
            "--proto",
            "=http,https",
            "--globoff",
            "--config",
            "-",
        ])
        .args(args);
    let header = format!("header = \"Authorization: Bearer {token}\"\n");
    if !bounded {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "cannot execute curl")?;
        child
            .stdin
            .take()
            .ok_or("curl stdin unavailable")?
            .write_all(header.as_bytes())
            .map_err(|_| "keeper request failed")?;
        let out = child
            .wait_with_output()
            .map_err(|_| "keeper request failed")?;
        return if out.status.success() {
            serde_json::from_slice(&out.stdout).map_err(|_| "keeper returned invalid JSON".into())
        } else {
            Err(format!("keeper unreachable for {key}"))
        };
    }
    let deadline = Instant::now() + timeout;
    let mut stdin = tempfile::tempfile().map_err(|_| "keeper request failed")?;
    stdin
        .write_all(header.as_bytes())
        .and_then(|()| stdin.rewind())
        .map_err(|_| "keeper request failed")?;
    command.stdin(stdin);
    let out = host_command::capture_until(
        &mut command,
        Some((deadline, deadline)),
        &mut false,
        false,
        Ok,
    )
    .map_err(|error| format!("keeper request for {key}: {error}"))?;
    if out.status.code() == Some(28) {
        return Err(format!("keeper request timed out for {key}"));
    }
    let payload = if matches!(response, Response::Strict) {
        let (payload, status) = out.stdout.split_at(out.stdout.len().saturating_sub(3));
        if !matches!(status, [b'2', b'0'..=b'9', b'0'..=b'9']) {
            return Err(format!(
                "keeper show did not return a 2xx response for {key}"
            ));
        }
        payload
    } else {
        &out.stdout
    };
    let answer = serde_json::from_slice::<Value>(payload);
    let missing = out.status.code() == Some(22)
        && answer.as_ref().is_ok_and(|row| row["error"] == "not_found");
    if !(out.status.success() || missing) {
        return Err(format!("keeper unreachable for {key}"));
    }
    answer.map_err(|_| "keeper returned invalid JSON".into())
}
