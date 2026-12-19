//! Installed CLI routing for the shared run query client.
use crate::{adapter, errors::ToolError, run_owner_client as owner};
use serde_json::Value;
use std::{ffi::OsString, io::Write, time::Duration};

const QUERY_USAGE: &str = "usage: plangraph-spawn [--state PATH] wait|status|result RUN_ID [--timeout SECONDS] [--local] [--verbose]\n       plangraph-spawn [--state PATH] ps [--local|--all-hosts] [--active]";

/// Identify read verbs after an optional global state override.
pub(crate) fn command(args: &[OsString]) -> Option<&str> {
    match args.first()?.to_str()? {
        "--state" => args.get(2)?.to_str(),
        flag if flag.starts_with("--state=") => args.get(1)?.to_str(),
        verb => Some(verb),
    }
}

/// Route installed compatibility verbs without intercepting daemon commands.
pub(crate) fn installed(args: &[OsString], out: &mut dyn Write) -> Option<Result<i32, String>> {
    let verb = command(args)?;
    match verb {
        "--help" | "-h" => Some(
            writeln!(
                out,
                "{QUERY_USAGE}\n       plangraph-spawn spawn|route|resume|cancel|shim [args]"
            )
            .map(|_| 0)
            .map_err(|e| e.to_string()),
        ),
        "result"
            if args.iter().any(|arg| {
                arg == "--seat-group"
                    || arg
                        .to_str()
                        .is_some_and(|arg| arg.starts_with("--seat-group="))
            }) =>
        {
            Some(compat(args))
        }
        "--version" | "wait" | "status" | "result" | "ps" | "shim" | "serve" => None,
        "route" => Some(route(args, out)),
        "spawn" => Some(spawn(args, out)),
        _ => Some(compat(args)),
    }
}

/// Read one run or the active fleet view with an optional local-only scope.
pub(crate) fn execute(args: &[OsString], out: &mut dyn Write) -> Result<i32, String> {
    let words: Vec<_> = args
        .iter()
        .map(|arg| arg.to_str().ok_or("non-UTF-8 argument"))
        .collect::<Result<_, _>>()?;
    let (verb, state, rest) = match words.as_slice() {
        ["--state", state, verb, rest @ ..] => (*verb, Some(*state), rest),
        [flag, verb, rest @ ..] if flag.starts_with("--state=") => {
            (*verb, flag.strip_prefix("--state="), rest)
        }
        [verb, rest @ ..] => (*verb, None, rest),
        [] => return Err(QUERY_USAGE.into()),
    };
    let mut state = state;
    let mut timeout = None;
    let mut scope = None;
    let mut id = None;
    let mut active = false;
    let mut flags = rest.iter().copied();
    while let Some(flag) = flags.next() {
        match flag {
            "--help" | "-h" => {
                writeln!(out, "{QUERY_USAGE}").map_err(|e| e.to_string())?;
                return Ok(0);
            }
            "--state" if state.is_none() => state = Some(flags.next().ok_or(QUERY_USAGE)?),
            flag if state.is_none() && flag.starts_with("--state=") => {
                state = flag.strip_prefix("--state=");
            }
            "--timeout" if verb == "wait" && timeout.is_none() => {
                timeout = Some(seconds(flags.next().ok_or(QUERY_USAGE)?)?);
            }
            flag if verb == "wait" && timeout.is_none() && flag.starts_with("--timeout=") => {
                timeout = Some(seconds(&flag["--timeout=".len()..])?);
            }
            "--local" if scope.is_none() => scope = Some(true),
            "--all-hosts" if verb == "ps" && scope.is_none() => scope = Some(false),
            "--active" if verb == "ps" && !active => active = true,
            "--verbose" => {}
            _ if verb != "ps" && !flag.starts_with('-') && id.is_none() => id = Some(flag),
            _ => return Err(QUERY_USAGE.into()),
        }
    }
    let timeout = match timeout {
        Some(seconds) if seconds < 0.0 => {
            eprintln!("timeout must be nonnegative");
            return Ok(1);
        }
        Some(seconds) => Some(duration(seconds)?),
        None => None,
    };
    let state = crate::state::resolve_state(state, |key| std::env::var_os(key))?;
    let local = scope.unwrap_or(false);
    if verb == "ps" {
        let rows = crate::records_ps::list(&state, local, active);
        write_json(out, &serde_json::json!({"runs":rows}))?;
        return Ok(0);
    }
    let id = id.ok_or(QUERY_USAGE)?;
    let row = if verb == "wait" {
        owner::wait(&state, id, local, timeout)
    } else {
        owner::read(&state, id, local, owner::QUERY_BUDGET)
    };
    let row = match row {
        Ok(row) => row,
        Err(error) => {
            eprintln!("{}", message(error));
            return Ok(1);
        }
    };
    if verb == "wait" && !owner::settled(&row) {
        eprintln!("run wait timed out: {id}");
        return Ok(1);
    }
    write_json(out, &row)?;
    Ok(if verb == "wait" {
        exit_code(&row)
    } else {
        saved_code(&row).unwrap_or(if row["status"] == "running" { 0 } else { 1 })
    })
}

/// Parse the compatibility CLI's signed seconds, rejecting nonfinite values.
fn seconds(text: &str) -> Result<f64, String> {
    text.parse::<f64>()
        .ok()
        .filter(|seconds| seconds.is_finite())
        .ok_or_else(|| "timeout must be a finite number".into())
}

/// Convert an accepted wait to a representable duration.
fn duration(seconds: f64) -> Result<Duration, String> {
    Duration::try_from_secs_f64(seconds)
        .map_err(|_| "timeout exceeds the supported duration".into())
}

/// Print the CLI JSON record without changing nested payloads.
fn write_json(out: &mut dyn Write, row: &Value) -> Result<(), String> {
    serde_json::to_writer_pretty(&mut *out, row).map_err(|e| e.to_string())?;
    writeln!(out).map_err(|e| e.to_string())
}

/// Preserve the shell result of a settled wait or a launch acknowledgement.
fn exit_code(row: &Value) -> i32 {
    if matches!(
        row["status"].as_str(),
        Some("running" | "queued" | "dry_run" | "completed")
    ) {
        0
    } else {
        saved_code(row).filter(|code| *code != 0).unwrap_or(1)
    }
}

/// Return a saved exit code only if it can be passed to the process.
fn saved_code(row: &Value) -> Option<i32> {
    row["exit_code"]
        .as_i64()
        .and_then(|code| code.try_into().ok())
}

/// Translate a tool error into its established display string.
fn message(error: ToolError) -> String {
    error.into_error_data().message.into_owned()
}

/// Run unaffected legacy commands with their existing streams and exit status.
fn compat(args: &[OsString]) -> Result<i32, String> {
    adapter::command(command(args) == Some("spawn"))
        .map_err(message)?
        .args(args)
        .status()
        .map(|status| status.code().unwrap_or(1))
        .map_err(|error| error.to_string())
}

/// Project the installed CLI route while preserving compatibility option parsing.
fn route(args: &[OsString], out: &mut dyn Write) -> Result<i32, String> {
    let mut cmd = adapter::command(false).map_err(message)?;
    cmd.args(args);
    let (code, stdout, stderr) =
        adapter::capture(cmd, Duration::from_secs(30), None).map_err(message)?;
    std::io::stderr()
        .write_all(&stderr)
        .map_err(|err| err.to_string())?;
    let Ok(mut plan) = serde_json::from_slice::<Value>(&stdout) else {
        out.write_all(&stdout).map_err(|err| err.to_string())?;
        return Ok(code);
    };
    if !plan.is_object() {
        out.write_all(&stdout).map_err(|err| err.to_string())?;
        return Ok(code);
    }
    let role = route_role(args);
    crate::dispatch_catalog::project(&mut plan, role, pg_worker_core::run::finalize::now());
    for line in plan["skipped"].as_array().into_iter().flatten() {
        if matches!(
            line["code"].as_str(),
            Some("gateway_transport_disabled" | "role_ineligible" | "conflicting_binding")
        ) || line["evidence"]["kind"] == "leg_disabled"
        {
            let diagnostic = format!(
                "skip {}: {}",
                line["leg"].as_str().unwrap_or_default(),
                line["reason"].as_str().unwrap_or_default()
            );
            let diagnostic = pg_worker_core::redact::redact(&diagnostic);
            if !String::from_utf8_lossy(&stderr)
                .lines()
                .any(|line| line == diagnostic)
            {
                eprintln!("{diagnostic}");
            }
        }
    }
    write_json(out, &plan)?;
    Ok(
        if code == 0 && plan["error"] == crate::dispatch_catalog::NO_ELIGIBLE_LEG {
            2
        } else {
            code
        },
    )
}

/// Read the last role selector, including the compatibility parser's unambiguous prefixes.
fn route_role(args: &[OsString]) -> &str {
    let mut flags = args.iter().filter_map(|arg| arg.to_str());
    let mut role = "implement";
    while let Some(flag) = flags.next() {
        let (name, value) = flag
            .split_once('=')
            .map_or((flag, None), |(name, value)| (name, Some(value)));
        if matches!(name, "--ro" | "--rol" | "--role") {
            role = value.or_else(|| flags.next()).unwrap_or(role);
        }
    }
    role
}

struct SpawnOptions<'a> {
    forwarded: Vec<OsString>,
    state: Option<&'a str>,
    wait: Duration,
    review: bool,
}

/// Extract the wait budget and reject disabled pins without reading the legacy card or prompt.
fn spawn_options(args: &[OsString]) -> Result<SpawnOptions<'_>, String> {
    let mut forwarded = Vec::with_capacity(args.len());
    let mut state = None;
    let mut wait: f64 = 0.0;
    let mut role = None;
    let mut seats = false;
    let mut flags = args.iter().peekable();
    while let Some(arg) = flags.next() {
        if arg == "--" {
            forwarded.push(arg.clone());
            forwarded.extend(flags.cloned());
            break;
        }
        if forwarded.is_empty() && arg == "--state" {
            let path = flags.next().ok_or("missing --state value")?;
            state = path.to_str();
            forwarded.extend([arg.clone(), path.clone()]);
        } else if let Some(path) = arg
            .to_str()
            .and_then(|arg| arg.strip_prefix("--state="))
            .filter(|_| forwarded.is_empty())
        {
            state = Some(path);
            forwarded.push(arg.clone());
        } else if arg == "--wait" {
            wait = seconds(
                flags
                    .next()
                    .and_then(|seconds| seconds.to_str())
                    .ok_or("missing --wait value")?,
            )?;
        } else if let Some(value) = arg.to_str().and_then(|arg| arg.strip_prefix("--wait=")) {
            wait = seconds(value)?;
        } else {
            if let Some(flag) = arg.to_str() {
                let selector = match flag.split_once('=') {
                    Some(("--leg" | "--model", value)) => Some(value),
                    None if matches!(flag, "--leg" | "--model") => {
                        flags.peek().and_then(|value| value.to_str())
                    }
                    _ => None,
                };
                if let Some(model) = selector {
                    crate::dispatch_transport::reference(model).map_err(message)?;
                }
            }
            if arg == "--role" {
                role = flags.peek().and_then(|arg| arg.to_str());
            } else if let Some(value) = arg.to_str().and_then(|arg| arg.strip_prefix("--role=")) {
                role = Some(value);
            }
            seats |= arg == "--seats";
            forwarded.push(arg.clone());
        }
    }
    Ok(SpawnOptions {
        forwarded,
        state,
        wait: duration(wait.max(0.0))?,
        review: seats || role == Some("review"),
    })
}

/// Submit once with the compatibility adapter and wait on the admitted Rust run view.
fn spawn(args: &[OsString], out: &mut dyn Write) -> Result<i32, String> {
    let SpawnOptions {
        forwarded,
        state,
        wait,
        review,
    } = spawn_options(args)?;
    // Review admission owns replacement scheduling, including seats with no run ID yet.
    if review {
        return compat(args);
    }
    if wait.is_zero() {
        return compat(&forwarded);
    }
    let state = crate::state::resolve_state(state, |key| std::env::var_os(key))?;
    let mut cmd = adapter::command(true).map_err(message)?;
    cmd.args(forwarded);
    let (code, bytes, diagnostic) =
        adapter::run_command(cmd, Duration::from_secs(380)).map_err(message)?;
    let Ok(mut row) = serde_json::from_slice::<Value>(&bytes) else {
        out.write_all(&bytes).map_err(|error| error.to_string())?;
        if !diagnostic.is_empty() {
            eprintln!("{diagnostic}");
        }
        return Ok(code);
    };
    owner::wait_spawn(&state, &mut row, wait).map_err(message)?;
    let code = spawn_exit_code(&row, code);
    if !diagnostic.is_empty() {
        eprintln!("{diagnostic}");
    }
    write_json(out, &row)?;
    Ok(code)
}

/// Preserve the first writer failure and require a seat capable of delivering a verdict.
fn spawn_exit_code(row: &Value, adapter_code: i32) -> i32 {
    if let Some(seats) = row["seats"].as_array() {
        return i32::from(!seats.iter().any(|seat| {
            matches!(
                seat["status"].as_str(),
                Some("dry_run" | "running" | "completed")
            )
        }));
    }
    if let Some(writers) = row["writers"].as_array() {
        return writers
            .iter()
            .map(|row| spawn_exit_code(row, 0))
            .find(|code| *code != 0)
            .unwrap_or(0);
    }
    if row["status"].is_string() {
        exit_code(row)
    } else {
        adapter_code
    }
}
