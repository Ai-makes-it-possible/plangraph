//! The one launch of a role from a handoff and the proof that it ran, with its single retry.

use super::super::prompt;
use super::{
    in_role, launch_spec, read_json, release_stamp, session_id, stop, write_json, Ctx, Host,
    STARTED,
};
use serde_json::{json, Value};
use std::{fs, path::Path};

/// Looks of the retry guard at the roster after a failed launch, and the wait between them.
const GUARD_LOOKS: usize = 3;
const GUARD_WAIT_S: f64 = 2.0;

/// How many trailing stderr lines a failed launch reports.
const STDERR_LINES: usize = 6;

/// Format a launch failure with bounded stderr and unambiguous argument boundaries.
fn launch_error(message: &str, argv: &[String], stderr: &str) -> String {
    let lines: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail = lines[lines.len().saturating_sub(STDERR_LINES)..].join(" | ");
    let argv = serde_json::json!(argv);
    if tail.is_empty() {
        format!("{message}; argv={argv}")
    } else {
        format!("{message}: {tail}; argv={argv}")
    }
}

/// Starts the role from `handoff` through the session launcher and returns the new session id.
/// The launcher gets the handoff by `--handoff`, so its snapshot pair is found whatever session
/// the launch record names. A `minimal` launch drops the record's prompt body.
pub fn launch(
    host: &dyn Host,
    ctx: &Ctx,
    role: &str,
    spec: &Value,
    handoff: &Path,
    minimal: bool,
    admit: impl FnOnce(&mut Vec<String>) -> Result<(), String>,
) -> Result<String, String> {
    let restart = ctx.state.join("launch").join(format!("{role}.restart.md"));
    let original = match &spec["prompt_file"] {
        _ if minimal => None,
        Value::Null => None,
        Value::String(path) => Some(Path::new(path)),
        _ => return Err("restart prompt: original_unreadable: prompt_file is no path".into()),
    };
    let rendered = prompt::render(role, handoff, original)
        .map_err(|error| format!("restart prompt: {error}"))?;
    prompt::publish(&restart, &rendered).map_err(|e| format!("restart record unwritable: {e}"))?;
    let cwd = spec["cwd"].as_str().unwrap_or("/");
    let mut argv = ctx.launcher.clone();
    argv.extend([
        role.to_owned(),
        cwd.to_owned(),
        spec["model"].as_str().unwrap_or_default().to_owned(),
        spec["effort"].as_str().unwrap_or_default().to_owned(),
        restart.display().to_string(),
        "--respawn".to_owned(),
        "--handoff".to_owned(),
        handoff.display().to_string(),
    ]);
    for (flag, key) in [("--host", "host"), ("--mcp", "mcp")] {
        if let Some(value) = spec[key].as_str().filter(|v| !v.is_empty()) {
            argv.extend([flag.to_owned(), value.to_owned()]);
        }
    }
    admit(&mut argv)?;
    let (code, stdout, stderr) = host
        .run_captured(&argv)
        .map_err(|e| launch_error(&format!("launch failed: {e}"), &argv, ""))?;
    let id = STARTED
        .captures_iter(&stdout)
        .last()
        .map(|m| m[1].to_owned());
    match (code, id) {
        (0, Some(id)) => Ok(id),
        (0, None) => Err(launch_error(
            "launch output has no started session id",
            &argv,
            &stderr,
        )),
        (code, _) => Err(launch_error(
            &format!("launcher exit {code}"),
            &argv,
            &stderr,
        )),
    }
}

/// Waits until the session has an assistant turn and a live agents row; false at the deadline.
pub fn confirm(host: &dyn Host, ctx: &Ctx, id: &str) -> bool {
    let deadline = host.now() + ctx.confirm_s;
    loop {
        let live = host
            .roster()
            .is_ok_and(|rows| rows.iter().any(|r| session_id(r) == id && host.live(r)));
        if live && host.assistant_turn(id) {
            return true;
        }
        if host.now() >= deadline {
            return false;
        }
        host.wait(ctx.step_s);
    }
}

/// Promotes the role's `.pending.json` (written by a deferred launch) to its launch record once
/// the start is proven, naming the proven session; the record is then what the next restart reads.
fn promote_pending(state: &Path, role: &str, id: &str) {
    let launch = state.join("launch");
    let pending = launch.join(format!("{role}.pending.json"));
    let Some(mut doc) = read_json(&pending).filter(Value::is_object) else {
        return;
    };
    if doc["session_id"]
        .as_str()
        .is_none_or(|s| s.is_empty() || s == id)
    {
        doc["session_id"] = json!(id);
        if write_json(&launch.join(format!("{role}.json")), &doc).is_ok() {
            let _ = fs::remove_file(&pending);
        }
    }
}

/// Starts the role and proves it ran; a start that is not proven in time is stopped
/// and retried once. Returns the proven session id, or why none was.
pub fn start_role(
    host: &dyn Host,
    ctx: &Ctx,
    role: &str,
    spec: &Value,
    handoff: &Path,
    mut admit: impl FnMut(&mut Vec<String>) -> Result<(), String>,
) -> Result<String, String> {
    let mut last = String::new();
    // Sessions of the role live before the first launch; any other id that shows up later
    // is a start of this call, whatever its timestamp.
    let record = |ctx: &Ctx| {
        launch_spec(&ctx.state, role).and_then(|s| s["session_id"].as_str().map(str::to_owned))
    };
    let live_ids = |rows: &[Value], record: Option<&str>| -> Vec<String> {
        rows.iter()
            .filter(|r| in_role(r, role, record) && host.live(r))
            .map(|r| session_id(r).to_owned())
            .collect()
    };
    let before = match host.roster() {
        Ok(rows) => live_ids(&rows, record(ctx).as_deref()),
        Err(_) => Vec::new(),
    };
    // A launcher refusal is deterministic: the retry starts from the handoff alone.
    let mut minimal = false;
    for attempt in 0..2 {
        let mut refused = false;
        let check = |argv: &mut Vec<String>| admit(argv).inspect_err(|_| refused = true);
        match launch(host, ctx, role, spec, handoff, minimal, check) {
            Ok(id) if confirm(host, ctx, &id) => {
                promote_pending(&ctx.state, role, &id);
                return Ok(id);
            }
            Ok(id) => {
                last = format!(
                    "session {id} showed no assistant turn and live row in {} s",
                    ctx.confirm_s
                );
                // An unproven start must not stay beside its retry: one live session per role.
                stop(host, &id);
            }
            Err(error) if refused => {
                release_stamp(&ctx.state, role);
                return Err(error);
            }
            Err(error) => {
                minimal = error.starts_with("launcher exit");
                last = error;
            }
        }
        // A launch that failed may still have started a session (a timed-out launcher, an
        // output without an id, a row not yet listed): look again for a short while and retry
        // only when no session of the role beyond those from before appeared.
        if attempt == 0 {
            for look in 0..GUARD_LOOKS {
                match host.roster() {
                    Ok(rows) => {
                        let now = live_ids(&rows, record(ctx).as_deref());
                        if now.iter().any(|id| !before.contains(id)) {
                            last = format!("{last}; a session of {role} is still live, no retry");
                            release_stamp(&ctx.state, role);
                            return Err(last);
                        }
                    }
                    Err(e) => {
                        last = format!("{last}; roster unreadable ({e}), no retry");
                        release_stamp(&ctx.state, role);
                        return Err(last);
                    }
                }
                if look + 1 < GUARD_LOOKS {
                    host.wait(GUARD_WAIT_S);
                }
            }
        }
    }
    // A failed start is not a launch: the next launcher must not meet the quiet window.
    release_stamp(&ctx.state, role);
    Err(last)
}
