//! Installed CLI routing for the shared run query client.
use crate::{adapter, errors::ToolError, run_owner_client as owner};
use serde_json::Value;
use std::{ffi::OsString, io::Write, time::Duration};

const QUERY_USAGE: &str = "usage: plangraph-spawn [--state PATH] wait|status|result RUN_ID [--timeout SECONDS] [--local] [--verbose]\n       plangraph-spawn result RUN_ID --checked-item ITEM --checked-head HEAD\n       plangraph-spawn [--state PATH] ps [--local|--all-hosts] [--active]";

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
            if args.iter().any(|arg| {
                arg.to_str().is_some_and(|arg| {
                    arg.starts_with("--checked-item") || arg.starts_with("--checked-head")
                })
            }) {
                Some(Err(QUERY_USAGE.into()))
            } else {
                Some(compat(args))
            }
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
    let mut checked_item = None;
    let mut checked_head = None;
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
            "--checked-item" if verb == "result" && checked_item.is_none() => {
                checked_item = Some(flags.next().ok_or(QUERY_USAGE)?);
            }
            "--checked-head" if verb == "result" && checked_head.is_none() => {
                checked_head = Some(flags.next().ok_or(QUERY_USAGE)?);
            }
            _ if verb != "ps" && !flag.starts_with('-') && id.is_none() => id = Some(flag),
            _ => return Err(QUERY_USAGE.into()),
        }
    }
    match (checked_item, checked_head) {
        (Some(item), Some(head)) if scope.is_none() && state.is_none() => {
            let result =
                pg_worker_core::review_split::checked_review(id.ok_or(QUERY_USAGE)?, item, head)?;
            write_json(out, &result)?;
            return Ok(0);
        }
        (None, None) => {}
        _ => return Err(QUERY_USAGE.into()),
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
        if let Some(error) = row["remote_query_error"].as_str() {
            eprintln!("{error}");
        }
        return Ok(1);
    }
    if matches!(verb, "wait" | "result") {
        report_failure(&row);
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
    let verb = command(args);
    let mut legacy = adapter::command(verb == Some("spawn")).map_err(message)?;
    // These verbs start seats or runs themselves; `spawn` is already in the agent class.
    if matches!(verb, Some("recheck" | "probe")) {
        legacy = pg_worker_core::priority::agent(legacy);
    }
    legacy
        .args(args)
        .status()
        .map(|status| status.code().unwrap_or(1))
        .map_err(|error| error.to_string())
}

struct SpawnOptions<'a> {
    forwarded: Vec<OsString>,
    state: Option<&'a str>,
    wait: Duration,
    review: bool,
    launch_budget: Duration,
}

/// Extract the wait budget without interpreting the legacy spawn card or prompt.
fn spawn_options(args: &[OsString]) -> Result<SpawnOptions<'_>, String> {
    let mut forwarded = Vec::with_capacity(args.len());
    let mut state = None;
    let mut wait: f64 = 0.0;
    let mut role = None;
    let mut seats = false;
    let mut launch_budget = crate::lane_admit::spawn_adapter_budget(false);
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
            if arg == "--role" {
                role = flags.peek().and_then(|arg| arg.to_str());
            } else if let Some(value) = arg.to_str().and_then(|arg| arg.strip_prefix("--role=")) {
                role = Some(value);
            }
            let card = if arg == "--card" {
                flags.peek().and_then(|arg| arg.to_str())
            } else {
                arg.to_str().and_then(|arg| arg.strip_prefix("--card="))
            };
            if let Some(card) = card {
                launch_budget = card_budget(card)?;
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
        launch_budget,
    })
}

/// Recognize a batch card solely to give its launcher time to reconcile a Keeper request.
fn card_budget(card: &str) -> Result<Duration, String> {
    let parsed = if let Some(path) = card.strip_prefix('@') {
        pg_worker_core::run::record_file::read_json(std::path::Path::new(path)).ok()
    } else {
        serde_json::from_str::<Value>(card).ok()
    };
    crate::lane_admit::spawn_budget(&parsed.unwrap_or_default())
}

/// Submit once with the compatibility adapter and wait on the admitted Rust run view.
fn spawn(args: &[OsString], out: &mut dyn Write) -> Result<i32, String> {
    let SpawnOptions {
        forwarded,
        state,
        wait,
        review,
        launch_budget,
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
    if launch_budget == crate::lane_admit::spawn_adapter_budget(true) {
        adapter::bind_batch_deadline(&mut cmd, launch_budget);
    }
    let (code, bytes, diagnostic) = adapter::run_command(cmd, launch_budget).map_err(message)?;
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
    report_failure(&row);
    write_json(out, &row)?;
    Ok(code)
}

/// Print the stored diagnostic for completed failures, keeping stdout machine-readable.
fn report_failure(row: &Value) {
    if let Some(writers) = row["writers"].as_array() {
        writers.iter().for_each(report_failure);
    } else if owner::settled(row) && exit_code(row) != 0 {
        row["error"]
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .into_iter()
            .for_each(|error| eprintln!("{}", pg_worker_core::redact::redact(error)));
    }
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

#[cfg(test)]
mod checked_flag_tests {
    use super::*;

    /// Checked flags must never send a seat-group request through the compatibility launcher.
    #[test]
    fn installed_refuses_checked_seat_group_result() {
        for args in [
            vec![
                "result",
                "--seat-group",
                "group",
                "--checked-item",
                "demo:ONE",
            ],
            vec!["result", "--seat-group=group", "--checked-head=fixture"],
        ] {
            let args: Vec<OsString> = args.into_iter().map(OsString::from).collect();
            let mut output = Vec::new();
            assert_eq!(installed(&args, &mut output), Some(Err(QUERY_USAGE.into())));
            assert!(output.is_empty());
        }
    }

    /// Require both binding flags and refuse state or locality overrides before dispatch.
    #[test]
    fn checked_result_flags_require_one_exact_scope() {
        let head = "a".repeat(40);
        for (args, error) in [
            (
                vec!["result", "run-seat", "--checked-item", "demo:ONE"],
                QUERY_USAGE,
            ),
            (
                vec!["result", "run-seat", "--checked-head", &head],
                QUERY_USAGE,
            ),
            (
                vec![
                    "--state",
                    "fixture",
                    "result",
                    "run-seat",
                    "--checked-item",
                    "demo:ONE",
                    "--checked-head",
                    &head,
                ],
                QUERY_USAGE,
            ),
            (
                vec![
                    "result",
                    "run-seat",
                    "--local",
                    "--checked-item",
                    "demo:ONE",
                    "--checked-head",
                    &head,
                ],
                QUERY_USAGE,
            ),
            (
                vec![
                    "result",
                    "run-seat",
                    "--checked-item",
                    "demo:ONE",
                    "--checked-head",
                    "bad",
                ],
                "invalid checked review scope",
            ),
        ] {
            let args = args.into_iter().map(OsString::from).collect::<Vec<_>>();
            let mut out = Vec::new();
            assert_eq!(execute(&args, &mut out).unwrap_err(), error);
            assert!(out.is_empty());
        }
    }
}
