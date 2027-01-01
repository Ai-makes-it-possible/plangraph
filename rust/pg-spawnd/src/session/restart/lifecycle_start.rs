//! The one launch of a role from a handoff and the proof that it ran, with its single retry.

use super::super::{
    prompt,
    ready::{observe, PeerProof, PROOF_PREFIX, REFUSED_LINE},
};
use super::{
    confirmation::confirm, in_role, launch_spec, promote_pending, ready_exit, release_stamp,
    session_id, stop, Ctx, Host, STARTED,
};
use serde_json::Value;
use std::{cell::Cell, fs, path::Path};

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

pub(in crate::session::restart) type Admit<'a> = dyn FnMut(
        &mut Vec<String>,
        &PeerProof,
        &Path,
    ) -> Result<(Vec<String>, tempfile::NamedTempFile), String>
    + 'a;

pub(in crate::session::restart) type ReadyAdmission<'a, 'b> = (&'a mut Admit<'b>, &'a Cell<bool>);

pub(in crate::session::restart) struct Started {
    pub(in crate::session::restart) id: String,
    pub(in crate::session::restart) peers: Vec<String>,
}

struct Attempt {
    result: Result<String, String>,
    proof: Option<PeerProof>,
}

enum LaunchError {
    Refused(String),
    Failed(String),
}

impl From<String> for LaunchError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

/// Give the child a staged prompt so it can publish after its final admission check.
fn attempt(
    host: &dyn Host,
    ctx: &Ctx,
    role: &str,
    spec: &Value,
    handoff: &Path,
    minimal: bool,
    admit: Option<(
        impl FnOnce(&mut Vec<String>, &Path) -> Result<tempfile::NamedTempFile, String>,
        &Cell<bool>,
    )>,
) -> Result<Attempt, LaunchError> {
    let restart = prompt::restart_path(&ctx.state, role);
    let original = match &spec["prompt_file"] {
        _ if minimal => None,
        Value::Null => None,
        Value::String(path) => Some(Path::new(path)),
        _ => {
            return Err(
                "restart prompt: original_unreadable: prompt_file is no path"
                    .to_owned()
                    .into(),
            )
        }
    };
    let rendered = prompt::render(role, handoff, original)
        .map_err(|error| format!("restart prompt: {error}"))?;
    let cwd = spec["cwd"].as_str().unwrap_or("/");
    let mut argv = ctx.launcher.clone();
    let prompt_index = argv.len() + 4;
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
    let unwritable = |error| format!("restart record unwritable: {error}");
    let staged = if let Some((admit, may_have_started)) = admit {
        let receipt = tempfile::Builder::new()
            .prefix(PROOF_PREFIX)
            .tempfile_in(handoff.parent().expect("frozen pair directory"))
            .map_err(unwritable)?;
        let binding = admit(&mut argv, receipt.path()).map_err(LaunchError::Refused)?;
        let staged = prompt::stage(&restart, &rendered).map_err(unwritable)?;
        argv[prompt_index] = staged.path().display().to_string();
        Some((staged, receipt, binding, may_have_started))
    } else {
        prompt::publish(&restart, &rendered).map_err(unwritable)?;
        None
    };
    let captured = host.run_captured(&argv);
    let proof = if let Some((_, receipt, _, may_have_started)) = &staged {
        match fs::read(receipt.path()) {
            Ok(bytes) if !bytes.is_empty() => {
                let proof = serde_json::from_slice::<PeerProof>(&bytes).map_err(|e| {
                    may_have_started.set(true);
                    LaunchError::Refused(format!("invalid ready launch receipt: {e}"))
                })?;
                if proof.may_have_started {
                    may_have_started.set(true);
                }
                Some(proof)
            }
            Ok(_) => None,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                may_have_started.set(true);
                return Err(LaunchError::Refused(format!(
                    "unreadable ready launch receipt: {e}"
                )));
            }
        }
    } else {
        None
    };
    let (code, stdout, stderr) = match captured {
        Ok(output) => output,
        Err(e) => {
            let error = launch_error(&format!("launch failed: {e}"), &argv, "");
            if let Some((_, _, _, may_have_started)) = &staged {
                if proof.is_none() {
                    may_have_started.set(true);
                    return Err(LaunchError::Refused(error));
                }
            }
            return Ok(Attempt {
                result: Err(error),
                proof,
            });
        }
    };
    if let Some((_, _, _, may_have_started)) = &staged {
        if code != 0 {
            if let Some(reason) = stdout
                .lines()
                .find_map(|line| line.strip_prefix(REFUSED_LINE))
            {
                return Err(LaunchError::Refused(reason.into()));
            }
        } else if !proof.as_ref().is_some_and(|proof| proof.may_have_started) {
            may_have_started.set(true);
            return Err(LaunchError::Refused(
                "launch output has no ready admission receipt".into(),
            ));
        }
    }
    let id = STARTED
        .captures_iter(&stdout)
        .last()
        .map(|m| m[1].to_owned());
    let result = match (code, id) {
        (0, Some(id))
            if proof
                .as_ref()
                .is_some_and(|proof| proof.sessions.contains(&id)) =>
        {
            return Err(LaunchError::Refused(format!(
                "launcher returned pre-existing session {id}"
            )));
        }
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
    };
    Ok(Attempt { result, proof })
}

/// Launch a role from a handoff without a direct ready guard.
#[cfg(test)]
pub(in crate::session::restart) fn launch(
    host: &dyn Host,
    ctx: &Ctx,
    role: &str,
    spec: &Value,
    handoff: &Path,
    minimal: bool,
) -> Result<String, String> {
    attempt(
        host,
        ctx,
        role,
        spec,
        handoff,
        minimal,
        None::<(fn(&mut Vec<String>, &Path) -> _, &Cell<bool>)>,
    )
    .map_err(|error| match error {
        LaunchError::Refused(reason) | LaunchError::Failed(reason) => reason,
    })?
    .result
}

/// Starts the role and proves it ran; a start that is not proven in time is stopped
/// and retried once. Returns the proven session id, or why none was.
pub(in crate::session::restart) fn start_role(
    host: &dyn Host,
    ctx: &Ctx,
    role: &str,
    spec: &Value,
    handoff: &Path,
    mut ready: Option<ReadyAdmission<'_, '_>>,
) -> Result<Started, String> {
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
    let mut before = if ready.is_none() {
        host.roster().map_or_else(
            |_| Vec::new(),
            |rows| live_ids(&rows, record(ctx).as_deref()),
        )
    } else {
        Vec::new()
    };
    // A launcher refusal is deterministic: the retry starts from the handoff alone.
    let mut minimal = false;
    let mut previous = PeerProof::default();
    let mut uncertain = false;
    for try_number in 0..2 {
        let check = ready.as_mut().map(|(admit, may_have_started)| {
            let check = |argv: &mut Vec<String>, receipt: &Path| {
                let (baseline, binding) = admit(argv, &previous, receipt)?;
                if uncertain {
                    return Err(format!("{last}; launch may still be running, no retry"));
                }
                merge_baseline(&mut before, baseline);
                Ok(binding)
            };
            (check, *may_have_started)
        });
        let (result, peers) = match attempt(host, ctx, role, spec, handoff, minimal, check) {
            Ok(Attempt { result, proof }) => {
                let peers = proof.map_or_else(Vec::new, |proof| {
                    merge_baseline(&mut before, proof.live.clone());
                    let idle = proof.idle.clone();
                    previous = proof;
                    idle
                });
                (result, peers)
            }
            Err(LaunchError::Refused(error)) => {
                if !uncertain {
                    release_stamp(&ctx.state, role);
                }
                return Err(error);
            }
            Err(LaunchError::Failed(error)) => (Err(error), Vec::new()),
        };
        match result {
            Ok(id) if before.contains(&id) => {
                release_stamp(&ctx.state, role);
                return Err(format!("launcher returned pre-existing session {id}"));
            }
            Ok(id) => {
                let launch = if ready.is_some() {
                    Some(ready_exit::pending_job(&ctx.state, role, &id).ok_or(
                        "launch record promotion: pending successor has no verified launch evidence",
                    )?)
                } else {
                    None
                };
                if confirm(
                    host,
                    ctx,
                    &id,
                    launch.as_ref().map(|(job, since)| (job.as_str(), *since)),
                ) {
                    let promoted = promote_pending(&ctx.state, role, &id, ready.is_some());
                    if ready.is_some() {
                        promoted?;
                    }
                    return Ok(Started { id, peers });
                }
                last = format!(
                    "session {id} showed no assistant turn and live row in {} s",
                    ctx.confirm_s
                );
                if ready.is_some() {
                    let exited =
                        launch.is_some_and(|(job, _)| ready_exit::verify_stopped(host, &id, &job));
                    if !exited {
                        return Err(format!(
                            "{last}; successor exit could not be verified, no retry"
                        ));
                    }
                    super::binding::settle(&ctx.state, role, &id);
                    previous.sessions.insert(id);
                    previous.acknowledged = false;
                    previous.may_have_started = false;
                } else {
                    stop(host, &id);
                }
            }
            Err(error) => {
                minimal = error.starts_with("launcher exit");
                last = error;
            }
        }
        if previous.acknowledged {
            return Err(format!(
                "{last}; acknowledged job may still be running, no retry"
            ));
        }
        if previous.may_have_started && !previous.failed_without_ack {
            // Keep the peer recheck for diagnostics, without spawning a second child.
            uncertain = true;
            continue;
        }
        // A launch that failed may still have started a session (a timed-out launcher, an
        // output without an id, a row not yet listed): look again for a short while and retry
        // only when no session of the role beyond those from before appeared.
        if try_number == 0 {
            for look in 0..GUARD_LOOKS {
                match host.roster() {
                    Ok(rows) => {
                        observe(&mut previous.sessions, &rows);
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
    if uncertain {
        return Err(format!("{last}; launch may still be running, no retry"));
    }
    release_stamp(&ctx.state, role);
    Err(last)
}

fn merge_baseline(before: &mut Vec<String>, sample: Vec<String>) {
    for id in sample {
        if !before.contains(&id) {
            before.push(id);
        }
    }
}
