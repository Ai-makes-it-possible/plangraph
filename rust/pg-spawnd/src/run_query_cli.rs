//! Installed CLI routing for the shared run query client.
use crate::{errors::ToolError, run_owner_client as owner};
use serde_json::Value;
use std::{
    ffi::{OsStr, OsString},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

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

/// Parse a finite, nonnegative wait budget.
fn seconds(text: &str) -> Result<Duration, String> {
    text.parse()
        .ok()
        .and_then(|n| Duration::try_from_secs_f64(n).ok())
        .ok_or_else(|| "timeout must be a finite nonnegative number".into())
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

/// Start the explicit checkout-compatible adapter with the installed Rust publisher.
fn compatibility_command() -> Result<(PathBuf, bool), String> {
    if let Some(adapter) = std::env::var_os("PG_SPAWND_ADAPTER") {
        let path = PathBuf::from(adapter);
        if !path.is_absolute() {
            return Err("route adapter could not start".into());
        }
        Ok((path, false))
    } else {
        let python = std::env::var_os("PG_SPAWND_PYTHON")
            .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into());
        Ok((python.into(), true))
    }
}

/// Bind compatibility publications to this release even if PATH contains another copy.
fn adapter_command(program: &OsStr, python: bool, args: &[OsString], publisher: &Path) -> Command {
    let mut command = Command::new(program);
    if python {
        command.args(["-m", "plangraph.spawner.cli"]);
    }
    command
        .env("PLANGRAPH_LIFECYCLE_PUBLISHER", publisher)
        .args(args);
    command
}

/// Run unaffected legacy commands with their existing streams and exit status.
fn compat(args: &[OsString]) -> Result<i32, String> {
    let (program, python) = compatibility_command()?;
    let publisher = std::env::current_exe().map_err(|e| e.to_string())?;
    adapter_command(program.as_os_str(), python, args, &publisher)
        .status()
        .map(|status| status.code().unwrap_or(1))
        .map_err(|error| error.to_string())
}

/// Extract the wait budget without interpreting the legacy spawn card or prompt.
fn spawn_options(args: &[OsString]) -> Result<(Vec<OsString>, Option<&str>, Duration), String> {
    let mut forwarded = Vec::with_capacity(args.len());
    let mut state = None;
    let mut wait = Duration::ZERO;
    let mut flags = args.iter();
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
            forwarded.push(arg.clone());
        }
    }
    Ok((forwarded, state, wait))
}

/// Submit once with the compatibility adapter and wait on the admitted Rust run view.
fn spawn(args: &[OsString], out: &mut dyn Write) -> Result<i32, String> {
    let (forwarded, state, wait) = spawn_options(args)?;
    if wait.is_zero() {
        return compat(&forwarded);
    }
    let state = crate::state::resolve_state(state, |key| std::env::var_os(key))?;
    let (program, python) = compatibility_command()?;
    let publisher = std::env::current_exe().map_err(|e| e.to_string())?;
    let cmd = crate::adapter::scoped_spawn_command(program.as_os_str(), |program| {
        adapter_command(program, python, &forwarded, &publisher)
    })
    .map_err(|error| error.to_string())?;
    let (code, bytes, diagnostic) =
        crate::adapter::run_command(cmd, Duration::from_secs(380)).map_err(message)?;
    let Ok(mut row) = serde_json::from_slice::<Value>(&bytes) else {
        out.write_all(&bytes).map_err(|error| error.to_string())?;
        if !diagnostic.is_empty() {
            eprintln!("{diagnostic}");
        }
        return Ok(code);
    };
    let started = Instant::now();
    let code = settle_spawn(&state, &mut row, started, wait)?;
    write_json(out, &row)?;
    Ok(code)
}

/// Refresh each admitted leaf under one bound while preserving group receipts.
fn settle_spawn(
    state: &Path,
    row: &mut Value,
    began: Instant,
    wait: Duration,
) -> Result<i32, String> {
    for key in ["seats", "writers"] {
        if let Some(rows) = row
            .get_mut(key)
            .and_then(Value::as_array_mut)
            .filter(|rows| !rows.is_empty())
        {
            let mut code = 0;
            for child in rows {
                let child_code = settle_spawn(state, child, began, wait)?;
                if key == "seats" {
                    if child_code == 0 {
                        code += 1;
                    }
                } else if code == 0 {
                    code = child_code;
                }
            }
            return Ok(if key == "seats" {
                i32::from(code == 0)
            } else {
                code
            });
        }
    }
    if let Some(id) = row["run_id"].as_str().filter(|_| !owner::settled(row)) {
        *row = owner::wait(state, id, false, Some(wait.saturating_sub(began.elapsed())))
            .map_err(message)?;
    }
    Ok(exit_code(row))
}
