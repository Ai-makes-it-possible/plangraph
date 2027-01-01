//! The successor step of `context_guard.py ready`: the ready marker names a checked
//! handoff and card; this starts the role from them directly, proves the start and
//! alerts once when it cannot. The watchdog stays the safety net behind it.

use super::{
    card,
    lifecycle::{
        claim_stamp, launch_spec, lock_role, other_live, outgoing_job, outgoing_process, own_role,
        read_json, retire_ready, role_stopped, session_id, sha256_of, spec_host_is_local,
        start_role, stop_verified, Ctx, Host, LockError,
    },
    ready::{digest, Binding, Check, Guard, Pair, PeerProof, BINDING_PREFIX},
};
use serde_json::Value;
use std::{
    cell::Cell,
    fs,
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(Debug, Eq, PartialEq)]
pub enum Outcome {
    /// The successor was started and proven; retirement of the ready session was requested.
    Started(String),
    /// Nothing was launched, for this reason (not an error: another launcher acted).
    Skipped(String),
    /// A launch was needed and failed; one alert was raised.
    Failed(String),
}

fn resolved(base: &Path, value: &Value) -> Option<PathBuf> {
    let path = Path::new(value.as_str().filter(|s| !s.is_empty())?);
    Some(if path.is_absolute() {
        path.to_owned()
    } else {
        base.join(path)
    })
}

/// Snapshot the saved prompt from the descriptor whose identity is compared with the pair.
fn snapshot_prompt(
    path: &Path,
    marker: &Value,
    pair: &Pair,
    frozen: &Pair,
) -> io::Result<(tempfile::NamedTempFile, Option<PathBuf>)> {
    let root = Path::new("/");
    let cwd = resolved(root, &marker["cwd"]).unwrap_or_else(|| root.to_owned());
    let sources = [
        (
            resolved(&cwd, &marker["handoff"]),
            &pair.handoff,
            &frozen.handoff,
        ),
        (resolved(&cwd, &marker["card"]), &pair.card, &frozen.card),
    ];
    for (original, selected, verified) in &sources {
        if path == *selected || original.as_deref() == Some(path) {
            let mut text = String::new();
            crate::record_file::open_record(verified)?.read_to_string(&mut text)?;
            return Ok((
                super::prompt::stage(&frozen.handoff, &text)?,
                Some((*verified).clone()),
            ));
        }
    }
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other("saved prompt is not a regular file"));
    }
    let aliases = |candidate: &Path| {
        fs::metadata(candidate)
            .is_ok_and(|found| found.dev() == metadata.dev() && found.ino() == metadata.ino())
    };
    let source = sources
        .into_iter()
        .find_map(|(original, selected, verified)| {
            (aliases(selected) || original.as_deref().is_some_and(aliases)).then_some(verified)
        });
    if let Some(verified) = source {
        file = crate::record_file::open_record(verified)?;
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok((
        super::prompt::stage(&frozen.handoff, &text)?,
        source.cloned(),
    ))
}

/// The handoff to start from once its bytes match the hash the marker recorded at ready:
/// the snapshot, else the original while it still has that hash. Err names why neither does.
pub fn verified_handoff(marker: &Value) -> Result<PathBuf, String> {
    let base = resolved(Path::new("/"), &marker["cwd"]).unwrap_or_else(|| PathBuf::from("/"));
    let expected = marker["handoff_sha256"].as_str();
    let mut problems = Vec::new();
    for key in ["handoff_snapshot", "handoff"] {
        let Some(path) = resolved(&base, &marker[key]) else {
            continue;
        };
        match (sha256_of(&path), expected) {
            (None, _) => problems.push(format!("{key} {} unreadable", path.display())),
            (Some(_), None) if key == "handoff" => return Ok(path), // a marker with no hash: unverified original
            (Some(_), None) => problems.push(format!("{key} has no handoff_sha256")),
            (Some(found), Some(want)) if found == want => return Ok(path),
            (Some(_), Some(_)) => problems.push(format!(
                "{key} {} does not match handoff_sha256",
                path.display()
            )),
        }
    }
    Err(problems.join("; "))
}

/// Run a verified ready handover under the role lock.
pub fn run(host: &dyn Host, ctx: &Ctx, marker_path: &Path) -> Outcome {
    let Some(marker) = read_json(marker_path) else {
        return Outcome::Skipped("ready marker unreadable".to_owned());
    };
    let Some(sid) = marker["session_id"].as_str() else {
        return Outcome::Skipped("ready marker names no session".to_owned());
    };
    let rows = match host.roster() {
        Ok(rows) => rows,
        Err(e) => return fail(host, sid, format!("agents roster unreadable: {e}")),
    };
    let Some(own) = rows.iter().find(|r| session_id(r) == sid) else {
        return Outcome::Skipped(format!("session {sid} is not in the agents roster"));
    };
    let role = own_role(&ctx.state, own);
    let spec = launch_spec(&ctx.state, &role);
    let config = ctx.ready_config.as_deref().filter(|_| {
        marker["v"] == 2
            && spec
                .as_ref()
                .is_some_and(|s| spec_host_is_local(s, &ctx.host))
    });
    let ready = config.map(|config| {
        let pair = Pair::select(&marker, &role)?;
        let guard = Guard::new(sid, marker["ts"].as_f64().unwrap_or_default(), host.now())?;
        Ok::<_, String>((config, pair, guard))
    });
    let guard_dir = card::attendance_dir(&std::env::home_dir().unwrap_or_default());
    let legacy_peer = |rows: &[Value]| {
        other_live(host, rows, &ctx.state, &role, sid)
            .map(session_id)
            .map_or(Ok(()), |id| Err(format!("live session {id} of {role}")))
    };
    let mut ready = match ready.transpose() {
        Ok(ready) => ready.map(|(config, pair, guard)| {
            (
                Check {
                    host,
                    state: &ctx.state,
                    config,
                    attendance: &guard_dir,
                    local: &ctx.host,
                    role: &role,
                },
                pair,
                guard,
            )
        }),
        Err(reason) => {
            return match legacy_peer(&rows) {
                Ok(()) => fail(host, &role, reason),
                Err(blocker) => Outcome::Skipped(format!("{blocker}; {reason}")),
            }
        }
    };
    let check_peers =
        |ready: &mut Option<(Check<'_>, Pair, Guard)>, rows: &[Value]| match ready.as_mut() {
            Some((check, _, guard)) => guard.check(check, rows).map(|_| ()),
            None => legacy_peer(rows),
        };
    if let Err(why) = check_peers(&mut ready, &rows) {
        return Outcome::Skipped(why);
    }
    if marker["v"] == 2
        && ctx.ready_config.is_some()
        && spec
            .as_ref()
            .is_some_and(|spec| !spec_host_is_local(spec, &ctx.host))
    {
        return Outcome::Skipped("ready launch target is no longer local".to_owned());
    }
    let handoff = match &ready {
        Some((_, pair, _)) => Ok(pair.handoff.clone()),
        None => verified_handoff(&marker),
    };
    let handoff = match handoff {
        Ok(path) => path,
        Err(why) => {
            return fail(
                host,
                &role,
                format!("no verified handoff, no launch: {why}"),
            )
        }
    };
    let Some(mut spec) = spec else {
        return fail(
            host,
            &role,
            format!(
                "no launch spec for {role}; relaunch by hand from {}",
                handoff.display()
            ),
        );
    };
    let _lock = match lock_role(&ctx.state, &role) {
        Ok(lock) => lock,
        Err(LockError::Busy) => {
            return Outcome::Skipped("another launcher holds the role lock".to_owned())
        }
        Err(LockError::Io(e)) => return fail(host, &role, format!("role lock unusable: {e}")),
    };
    // An operator stop that raced this ready keeps the role down.
    if role_stopped(&ctx.state, &role) {
        return Outcome::Skipped("role deliberately stopped".to_owned());
    }
    // Under the lock the roster is read again: a launcher that held it before may have started one.
    let retirement = match host.roster() {
        Ok(rows) => {
            if let Err(why) = check_peers(&mut ready, &rows) {
                return Outcome::Skipped(why);
            }
            if ready.is_some() {
                let job = match outgoing_job(&ctx.state, &role, sid, &rows) {
                    Ok(job) => job.unwrap_or_else(|| sid.chars().take(8).collect()),
                    Err(reason) => return fail(host, &role, reason),
                };
                let process = outgoing_process(host, &rows, sid, &job, true);
                Some((job, process))
            } else {
                None
            }
        }
        Err(e) => return fail(host, &role, format!("agents roster unreadable: {e}")),
    };
    if let Err(reason) = host.handoff_check(sid, &role) {
        return fail(host, &role, reason);
    }
    let frozen = match &ready {
        Some((check, pair, _)) => match pair.freeze(&ctx.state, &role) {
            Ok(frozen) => {
                if let Err(error) = digest::stage(&role, sid, &frozen.0.card, check.config) {
                    return fail(
                        host,
                        &role,
                        format!("ready digest binding unwritable: {error}"),
                    );
                }
                Some(frozen)
            }
            Err(reason) => return fail(host, &role, reason),
        },
        None => None,
    };
    let _prompt = if let (Some((_, pair, guard)), Some((frozen, _))) = (&mut ready, &frozen) {
        let path = Path::new(spec["prompt_file"].as_str().expect("launch spec prompt"));
        match snapshot_prompt(path, &marker, pair, frozen) {
            Ok((staged, source)) => {
                spec["prompt_file"] = serde_json::json!(staged.path());
                guard.prompt_source = source;
                Some(staged)
            }
            Err(error) => {
                return fail(
                    host,
                    &role,
                    format!("restart prompt: original_unreadable: {error}"),
                )
            }
        }
    } else {
        None
    };
    if let Err(reason) = claim_stamp(&ctx.state, &role, &handoff, host.now()) {
        return Outcome::Skipped(reason);
    }
    let handoff = frozen
        .as_ref()
        .map_or(handoff.as_path(), |(pair, _)| &pair.handoff);
    let may_have_started = Cell::new(false);
    let mut admit = |argv: &mut Vec<String>, previous: &PeerProof, receipt: &Path| {
        let (check, _, guard) = ready.as_mut().expect("ready guard");
        guard.inherit(previous);
        let rows = host
            .roster()
            .map_err(|e| format!("agents roster unreadable: {e}"))?;
        let proof = guard.check(check, &rows)?;
        let mut binding = Binding {
            pair: frozen.as_ref().expect("verified pair").0.clone(),
            guard: guard.clone(),
        };
        binding.guard.receipt = Some(receipt.into());
        let file = tempfile::Builder::new()
            .prefix(BINDING_PREFIX)
            .tempfile_in(handoff.parent().expect("frozen pair directory"))
            .map_err(|error| error.to_string())?;
        serde_json::to_writer(file.as_file(), &binding).map_err(|error| error.to_string())?;
        argv.extend([
            "--card".into(),
            format!("{}{}", card::READY_CARD, file.path().display()),
        ]);
        Ok((proof.live, file))
    };
    let check = frozen.as_ref().map(|_| {
        (
            &mut admit as &mut super::lifecycle::Admit<'_>,
            &may_have_started,
        )
    });
    let result = start_role(host, ctx, &role, &spec, handoff, check);
    let outcome = match result {
        Ok(started) => {
            for peer in started.peers {
                println!("ready successor {role}: left idle session {peer} running");
            }
            // The ready session has handed the role over; the watchdog stops it too, but a
            // session that stays live (an interactive one) is reported.
            let stopped = if let (Some((job, process)), Some((pair, _))) = (&retirement, &frozen) {
                if let Some(process) = process {
                    if let Err(error) = digest::record_retirement(&pair.card, sid, process) {
                        host.alert(&format!("ready successor {role}: cannot retain predecessor exit evidence: {error}"));
                    }
                }
                let stopped = retire_ready(host, sid, job, process.as_ref());
                if stopped {
                    if let Err(error) = digest::record_stop(&pair.card, sid) {
                        host.alert(&format!(
                            "ready successor {role}: cannot record predecessor exit: {error}"
                        ));
                    }
                }
                stopped
            } else {
                stop_verified(host, sid)
            };
            if !stopped {
                host.alert(&format!(
                    "ready successor {role}: could not verify exit of session {sid} after the stop"
                ));
            }
            Outcome::Started(started.id)
        }
        Err(reason) => fail(
            host,
            &role,
            format!("successor not started from {}: {reason}", handoff.display()),
        ),
    };
    // A launcher with an unconfirmed response may already be reading the pair.
    if may_have_started.get() {
        if let Some((_, dir)) = frozen {
            let _ = dir.keep();
        }
    }
    outcome
}

fn fail(host: &dyn Host, who: &str, reason: String) -> Outcome {
    host.alert(&format!("ready successor {who}: {reason}"));
    Outcome::Failed(reason)
}
