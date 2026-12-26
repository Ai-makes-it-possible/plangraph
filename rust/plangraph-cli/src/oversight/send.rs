//! Handing urgent lines to the fleet bus within the time the run has left.
use super::collect::REMOTE_TIMEOUT;
use super::finding::Finding;
use super::inbox::{entries, private_dirs, read_json, Store};
use super::outbox::{deliver, live, CANNOT_START};
use super::runner::Runtime;
use crate::atomic;
use pg_worker_core::bus_receipt::receipt_id;
use pg_worker_core::host_command::output_before;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

mod reports;
pub(super) use reports::record_unrecorded;
use reports::{report_client, report_missing_session};

/// No send of a run ends later than this after its start; the unit stops it after 90 s.
pub(super) const RUN_LIMIT: Duration = Duration::from_secs(75);
/// The folder, inside the spool, where the client writes the one line of a send.
pub(super) const STAGING: &str = "oversight";

/// The fleet-msg client's spool: its setting, else its place under the state folder.
pub(super) fn spool_dir<'a>(setting: impl Fn(&str) -> Option<&'a str>, home: &Path) -> PathBuf {
    let set = |name| setting(name).filter(|value| !value.is_empty());
    set("FLEET_MSG_SPOOL").map_or_else(
        || {
            let state = set("XDG_STATE_HOME");
            let state = state.map_or_else(|| home.join(".local/state"), PathBuf::from);
            state.join("plangraph/fleet-msg")
        },
        PathBuf::from,
    )
}

/// Deliver the urgent lines of one run, then drain the shared spool. The delivery has a lock of
/// its own, so that two runs never send at the same time: a run that finds it taken sends
/// nothing, leaves every line due and returns `None`. Else the receipts it could not write.
pub(super) fn delivery(
    store: &Store,
    runtime: &Runtime,
    now: i64,
    spool: &Path,
    urgent: &[Finding],
    end: Instant,
    log: &mut dyn FnMut(&str),
) -> Result<Option<Vec<String>>, String> {
    private_dirs(&store.root)?;
    let _lock = match atomic::try_lock(&store.root.join("delivery")) {
        Ok(lock) => lock,
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    discard_legacy_copies(spool)?;
    let program = crate::fleet_client::path(&runtime.home, &runtime.env).unwrap_or_else(|error| {
        // A config that cannot be read must not silence the lines that say so.
        log(&format!(
            "NOTIFY-CONFIG {error}; the default client is used"
        ));
        crate::fleet_client::unset_path(&runtime.home, &runtime.env)
    });
    let waiting = live(store, urgent)?;
    if let Some(why) = crate::fleet_client::missing(&program) {
        report_client(store, runtime, now, &program, Some(why), &waiting, log)?;
        return Ok(Some(Vec::new()));
    }
    let mut stopped = None;
    let site = crate::site::config::SiteConfig::load(&runtime.home).unwrap_or_default();
    let overseer = site.oversight.overseer_role;
    let session = waiting
        .iter()
        .any(|line| line.to.iter().any(|role| role == "overseer"))
        .then(|| crate::fleet_client::live_overseer(&runtime.home, &runtime.env, &overseer, end));
    let mut route_env = runtime.env.clone();
    let mut projected = None;
    let session = session.map(|result| {
        result.and_then(|target| {
            if let Some(inventory) = runtime
                .env
                .get("FLEET_MSG_INVENTORY")
                .filter(|value| !value.is_empty())
            {
                projected =
                    crate::fleet_client::live_inventory(Path::new(inventory), &overseer, &target)?;
                if let Some(inventory) = &projected {
                    route_env.insert(
                        "FLEET_MSG_INVENTORY".into(),
                        inventory.path().to_string_lossy().into_owned(),
                    );
                }
            }
            Ok(target)
        })
    });
    let missing_session = session.as_ref().and_then(|result| result.as_ref().err());
    report_missing_session(store, runtime, now, missing_session, &overseer)?;

    let mut addressed = waiting.clone();
    if let Some(Ok(target)) = &session {
        for line in &mut addressed {
            for role in &mut line.to {
                if role == "overseer" {
                    role.clone_from(target);
                }
            }
        }
    }
    let mut bus = bus(&program, spool, &route_env, &addressed, end);
    let send = |role: &str, message: &str| {
        let target = match (role, &session) {
            ("overseer", Some(Ok(target))) => target.as_str(),
            ("overseer", Some(Err(_))) => return Err(super::outbox::NO_SESSION.into()),
            _ => role,
        };
        let sent = bus(target, message);
        if let Err(error) = &sent {
            if error.starts_with(CANNOT_START) {
                stopped = Some(error.clone());
            }
        }
        sent
    };
    let unrecorded = deliver(store, &waiting, now, send, log);
    let left: Vec<_> = store.read()?.still_owed(&runtime.host, &[]);
    let why = stopped.as_deref();
    report_client(store, runtime, now, &program, why, &left, log)?;
    if why.is_none() {
        drain(&program, spool, &runtime.env, end);
    }
    Ok(Some(unrecorded))
}

/// Discard only copies owned by the old sending path. The inbox still holds their lines.
fn discard_legacy_copies(spool: &Path) -> Result<(), String> {
    let staging = spool.join(STAGING);
    if displaced(&staging) {
        return Ok(());
    }
    for entry in entries(&staging, true)? {
        if entry
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("attempt-"))
        {
            std::fs::remove_dir_all(entry).map_err(|error| error.to_string())?;
        }
    }
    for entry in entries(&staging, false)? {
        if is_message(&entry) {
            remove_copy(&entry)?;
        }
    }
    let list = staging.join("queued.list");
    crate::atomic::regular(&list).map_err(|error| error.to_string())?;
    let names = match std::fs::read_to_string(&list) {
        Ok(names) => names,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    for name in names.lines().map(Path::new) {
        if name.file_name() == Some(name.as_os_str()) && is_message(name) {
            remove_copy(&spool.join(name))?;
        }
    }
    remove_copy(&list)
}

/// A concurrent spool consumer may already have removed the named copy.
fn remove_copy(path: &Path) -> Result<(), String> {
    std::fs::remove_file(path)
        .or_else(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Ok(())
            } else {
                Err(error)
            }
        })
        .map_err(|error| error.to_string())
}

/// The sender of one run's urgent lines. No send ends after `end`: a recipient gets at most
/// the limit of one command, and no more than its share of what is left among those to come.
pub(super) fn bus<'a>(
    program: &'a Path,
    spool: &'a Path,
    env: &'a BTreeMap<String, String>,
    urgent: &[Finding],
    end: Instant,
) -> impl FnMut(&str, &str) -> Result<(), String> + 'a {
    let recipients = urgent.iter().flat_map(|finding| finding.to.iter().cloned());
    let mut waiting: BTreeSet<String> = recipients.collect();
    let mut budgets = BTreeMap::<String, Duration>::new();
    move |role, message| {
        let budget = budgets.entry(role.to_owned()).or_insert_with(|| {
            let to_come = u32::try_from(waiting.len().max(1)).unwrap_or(u32::MAX);
            waiting.remove(role);
            let share = end.saturating_duration_since(Instant::now()) / to_come;
            share.min(REMOTE_TIMEOUT)
        });
        let began = Instant::now();
        let result = push(program, spool, env, role, message, *budget, end);
        *budget = budget.saturating_sub(began.elapsed());
        result
    }
}

/// Run the local fleet bus client on a spool of ours. The command ends at the sooner of its own
/// `limit` and the run's `end`; past the end nothing starts.
fn client(
    program: &Path,
    staging: &Path,
    env: &BTreeMap<String, String>,
    args: &[&str],
    limit: Duration,
    end: Instant,
) -> Result<String, String> {
    let mut command = Command::new(program);
    command.envs(env).args(args).env("FLEET_MSG_SPOOL", staging);
    if limit.is_zero() || Instant::now() >= end {
        return Err("no time left to send in this run".into());
    }
    let reply = output_before(&mut command, limit, Some(end)).map_err(|error| {
        // Only a program that did not start carries an error of the system.
        match error.raw_os_error() {
            Some(_) => format!("{CANNOT_START}: {error}"),
            None => error.to_string(),
        }
    })?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

/// Give each invocation a private, empty spool. Only the inbox owns the retries of urgent
/// findings, including if the sender dies before cleaning up its own scratch directory.
fn push(
    program: &Path,
    spool: &Path,
    env: &BTreeMap<String, String>,
    role: &str,
    message: &str,
    limit: Duration,
    end: Instant,
) -> Result<(), String> {
    let staging = attempt(spool)?;
    let reply = client(
        program,
        staging.path(),
        env,
        &["send", role, message],
        limit,
        end,
    )?;
    if receipt_id(&reply).is_some() {
        Ok(())
    } else if reply.split_whitespace().next() == Some("queued") {
        Err("fleet-msg queued the line, not sent".into())
    } else {
        Err("delivery not confirmed".into())
    }
}

/// One pass over the shared spool with the time that is left. The client drains only when it
/// sends, so each queued message is sent again under its own id, which the receiver drops when
/// it already has it, and only a receipt for that id removes it. A recipient that gives none is
/// not tried again in this pass.
fn drain(program: &Path, spool: &Path, env: &BTreeMap<String, String>, end: Instant) {
    let mut unreached = BTreeSet::new();
    let mut queued = entries(spool, false).unwrap_or_default();
    queued.sort();
    for path in queued {
        if Instant::now() >= end {
            break;
        }
        if !is_message(&path) {
            continue;
        }
        let Ok(Some(entry)) = read_json::<Value>(&path) else {
            continue;
        };
        let [Some(id), Some(to), Some(text)] =
            ["msg_id", "to", "text"].map(|field| entry[field].as_str())
        else {
            continue;
        };
        if unreached.contains(to) {
            continue;
        }
        let Ok(staging) = attempt(spool) else {
            break;
        };
        let args = ["send", "--msg-id", id, "--", to, text];
        let reply = client(program, staging.path(), env, &args, REMOTE_TIMEOUT, end);
        if reply.is_ok_and(|reply| receipt_id(&reply) == Some(id)) {
            let _ = std::fs::remove_file(&path);
        } else {
            unreached.insert(to.to_owned());
        }
    }
}

/// Whether something else stands in place of the staging folder: a link would lead the moves and
/// deletes of a delivery into another folder.
fn displaced(staging: &Path) -> bool {
    std::fs::symlink_metadata(staging).is_ok_and(|found| !found.is_dir())
}

fn is_message(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "json")
}

/// Create a scratch spool below the oversight directory, never under the shared queue.
fn attempt(spool: &Path) -> Result<tempfile::TempDir, String> {
    let staging = spool.join(STAGING);
    if displaced(&staging) {
        return Err("the staging folder is not a directory".into());
    }
    private_dirs(&staging)?;
    tempfile::Builder::new()
        .prefix("attempt-")
        .tempdir_in(staging)
        .map_err(|error| error.to_string())
}

/// Install a fixture resolver that echoes the requested role.
#[cfg(all(test, unix))]
pub(super) fn fixture_resolver(home: &Path, body: &str) {
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    pg_worker_core::executable_test_support::write_private_executable(bin.join("fleet-name"), body);
}

#[cfg(test)]
#[path = "send_tests.rs"]
mod tests;
