//! Use the lane Keeper's authenticated curl transport for claim reads and writes.
use super::Login;
use pg_worker_core::host_command;
use serde_json::Value;
use std::{
    ffi::OsStr,
    fs,
    io::{Seek, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use url::Url;

fn explicit_http_target(target: &str) -> bool {
    let Some((scheme, rest)) = target.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !authority.is_empty()
        && !authority.contains('@')
        && !target.contains('\\')
        && !target
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
        && Url::parse(target)
            .is_ok_and(|url| url.has_host() && url.port() != Some(0) && url.fragment().is_none())
}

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
    if matches!(response, Response::Strict)
        && !args
            .last()
            .is_some_and(|target| explicit_http_target(target))
    {
        return Err("invalid PG_URL: an explicit HTTP or HTTPS Keeper URL is required".into());
    }
    let bounded = !matches!(response, Response::Legacy);
    if bounded && timeout < Duration::from_millis(1) {
        return Err(format!("keeper request timed out for {key}"));
    }
    let token = fs::read_to_string(token_file).map_err(|_| "keeper token file unreadable")?;
    let token = token.trim();
    if token.is_empty()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.=+/".contains(&b))
    {
        return Err("invalid keeper token".into());
    }
    command.arg("-q");
    if matches!(response, Response::Strict) {
        command.args(["--write-out", "%{http_code}", "--max-filesize", "1048576"]);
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
    let out = if matches!(response, Response::Strict) {
        // Keep curl in the supervised scope verifier's group, including while it reads stdin.
        command.stderr(Stdio::null()).output()
    } else {
        host_command::capture_until(
            &mut command,
            Some((deadline, deadline)),
            &mut false,
            false,
            Ok,
        )
    }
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

fn scope_login() -> Result<Login, String> {
    Login::from_env()
        .filter(|login| {
            !login.url.is_empty()
                && login
                    .token_file
                    .as_ref()
                    .is_some_and(|path| !path.is_empty())
        })
        .ok_or_else(|| "Keeper credentials are required to check the writer scope".into())
}

fn scope_timeout(deadline: Instant) -> Duration {
    deadline
        .saturating_duration_since(Instant::now())
        .min(Duration::from_secs(10))
}

/// Keep a legacy scope read on the verifier's strict transport.
pub(crate) fn scope_claim(key: &str, deadline: Instant) -> Result<Value, String> {
    let login = scope_login()?;
    let (url, token_file) = login.parts()?;
    show_with(
        Command::new("curl"),
        url,
        token_file,
        key,
        scope_timeout(deadline),
        ShowMode::Scope,
    )
}

/// Fetch the whole versioned roster from one committed Keeper view.
pub(crate) fn scope_roster(keys: &[&str], deadline: Instant) -> Result<Vec<Value>, String> {
    let login = scope_login()?;
    let (url, token_file) = login.parts()?;
    let target = format!("{}/v1/show", url.trim_end_matches('/'));
    let fields: Vec<_> = keys.iter().map(|key| format!("key={key}")).collect();
    let mut args = vec![
        "--fail",
        "--get",
        "--data-urlencode",
        "claim_roster=1",
        "--data-urlencode",
        "fmt=json",
    ];
    for field in &fields {
        args.extend(["--data-urlencode", field.as_str()]);
    }
    args.extend(["--", &target]);
    let mut reply = request(
        Command::new("curl"),
        token_file,
        &args,
        "the claim roster",
        scope_timeout(deadline),
        Response::Strict,
    )?;
    match reply.get_mut("claims").map(Value::take) {
        Some(Value::Array(rows)) if rows.len() == keys.len() => Ok(rows),
        _ => Err("Keeper did not confirm the committed claim roster".into()),
    }
}
