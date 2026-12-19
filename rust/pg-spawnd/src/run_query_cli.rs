//! Installed CLI routing for the shared run query client.
use crate::{
    adapter,
    dispatch_args::{self, SpawnOptions},
    errors::ToolError,
    run_owner_client as owner,
};
use serde_json::Value;
use std::{ffi::OsString, io::Write, time::Duration};

const QUERY_USAGE: &str = "usage: plangraph-spawn [--state PATH] wait|status|result RUN_ID [--timeout SECONDS] [--local] [--verbose]\n       plangraph-spawn [--state PATH] ps [--local|--all-hosts] [--active]";

pub(crate) use crate::dispatch_args::command;
#[cfg(unix)]
#[path = "dispatch_resume_cli.rs"]
mod resume_cli;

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
        "probe" => Some(dispatch_args::probe_options(args).and_then(|argv| compat(&argv))),
        #[cfg(unix)]
        "resume" | "recheck" => resume_cli::installed(args, out).or_else(|| Some(compat(args))),
        _ => Some(compat(args)),
    }
}

/// Read one run or the active fleet view with an optional local-only scope.
pub(crate) fn execute(args: &[OsString], out: &mut dyn Write) -> Result<i32, String> {
    dispatch_args::require_utf8(args)?;
    let (mut state, args) = dispatch_args::parts(args);
    let words: Vec<_> = args
        .iter()
        .map(|arg| arg.to_str().ok_or("non-UTF-8 argument"))
        .collect::<Result<_, _>>()?;
    let (verb, rest) = match words.as_slice() {
        [verb, rest @ ..] => (*verb, rest),
        [] => return Err(QUERY_USAGE.into()),
    };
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
pub(crate) fn seconds(text: &str) -> Result<f64, String> {
    text.parse::<f64>()
        .ok()
        .filter(|seconds| seconds.is_finite())
        .ok_or_else(|| "timeout must be a finite number".into())
}

/// Convert an accepted wait to a representable duration.
pub(crate) fn duration(seconds: f64) -> Result<Duration, String> {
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

/// Submit once with the compatibility adapter and wait on the admitted Rust run view.
fn spawn(args: &[OsString], out: &mut dyn Write) -> Result<i32, String> {
    let SpawnOptions {
        forwarded,
        state,
        wait,
        review,
    } = dispatch_args::spawn_options(args)?;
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
