//! Delivery of the queued worker alerts through the watchdog bridge.

use pg_worker_core::{host_command, host_link, run::record_io::ensure_private_dir};
use serde_json::json;
use std::{
    fs, io,
    io::Write,
    path::Path,
    process::Command,
    time::{Duration, Instant, SystemTime},
};

/// Move an outbox entry into `rejected` under a name that is free there.
fn set_aside(path: &Path, rejected: &Path) -> io::Result<()> {
    ensure_private_dir(rejected)?;
    let name = path.file_name().expect("outbox entry has a name");
    let mut to = rejected.join(name);
    let mut number = 0_u32;
    while fs::symlink_metadata(&to).is_ok() {
        number += 1;
        let mut numbered = name.to_owned();
        numbered.push(format!(".{number}"));
        to = rejected.join(numbered);
    }
    fs::rename(path, to)
}

/// Deliver queued alerts until `until`; the rest stay queued for the next tick.
pub(super) fn deliver(state: &Path, out: &mut dyn Write, until: Instant) -> Result<(), String> {
    let outbox = state.join("watchdog/outbox");
    let entries = match fs::read_dir(outbox) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("worker alert outbox unavailable: {error}")),
    };
    let rejected = state.join("watchdog/rejected");
    let (mut paths, mut misplaced, mut failed) = (Vec::new(), Vec::new(), Vec::new());
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("could not read worker alert outbox: {error}"))?;
        let name = entry.file_name();
        if !name.to_str().is_some_and(host_link::worker_alert_filename) {
            continue;
        }
        let path = entry.path();
        // The entry itself, not what a link points to.
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => paths.push((meta.modified().ok(), path)),
            Ok(_) => misplaced.push(path),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => failed.push(format!("{}: {error}", name.to_string_lossy())),
        }
    }
    // What is no regular file cannot be an alert. It is moved aside at once, so that one tick
    // reports it and it takes no place in the queue.
    misplaced.sort();
    for path in misplaced {
        let why = "is no regular file";
        let moved = set_aside(&path, &rejected);
        let local = moved
            .as_ref()
            .err()
            .map_or_else(String::new, |error| format!("; cannot quarantine: {error}"));
        let name = path.file_name().expect("outbox entry has a name");
        failed.push(format!("{} {why}{local}", name.to_string_lossy()));
        writeln!(
            out,
            "{}",
            json!({"outbox_file":name.to_string_lossy(), "error":format!("worker alert {why}"),
            "quarantined":moved.is_ok()})
        )
        .map_err(|error| error.to_string())?;
    }
    // Oldest first; a failed delivery renews its file, so it cannot hold back the ones behind it.
    paths.sort();
    for (_, path) in paths {
        let name = path.file_name().expect("outbox entry has a name");
        if Instant::now() >= until {
            break;
        }
        // Changed since it was listed: the next tick sets it aside.
        if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
            continue;
        }
        let result = host_command::capture(
            Command::new("plangraph")
                .arg("host-link-deliver")
                .arg(&path),
            Duration::from_secs(12),
        );
        let cause = delivery_cause(&result);
        let (reason, permanent, action) = match result.ok().and_then(|reply| reply.status.code()) {
            Some(0) => (
                "could not acknowledge delivered worker alert locally",
                false,
                Some(fs::remove_file(&path)),
            ),
            Some(host_link::WORKER_ALERT_REFUSED_EXIT) => (
                "Keeper refused worker alert",
                true,
                Some(
                    ensure_private_dir(&rejected)
                        .and_then(|()| fs::rename(&path, rejected.join(name))),
                ),
            ),
            _ => ("Keeper did not acknowledge worker alert", false, None),
        };
        let local = match action {
            Some(Err(error)) if error.kind() == io::ErrorKind::NotFound && !path.exists() => {
                continue
            }
            Some(Ok(())) if !permanent => continue,
            Some(Err(error)) => Some(error),
            _ => None,
        };
        // A quarantined file is gone, and an unrenewed one only keeps its place.
        let mut renew = fs::File::options();
        // A pipe put in the file's place must not hold the tick.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(
            &mut renew,
            libc::O_NONBLOCK | libc::O_NOFOLLOW,
        );
        let _ = renew
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(SystemTime::now()));
        let quarantined = permanent && local.is_none();
        let step = if permanent { "quarantine" } else { "remove" };
        let local = local.map_or_else(String::new, |error| format!("; cannot {step}: {error}"));
        failed.push(format!(
            "{} {reason} ({cause}){local}",
            name.to_string_lossy()
        ));
        writeln!(
            out,
            "{}",
            json!({"outbox_file":name.to_string_lossy(), "error":reason,
            "quarantined":quarantined})
        )
        .map_err(|error| error.to_string())?;
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "one or more worker alerts failed delivery: {}",
            failed.join("; ")
        ))
    }
}

/// How the delivery command ended: its exit code. Its output is not passed on.
fn delivery_cause(result: &io::Result<std::process::Output>) -> String {
    let reply = match result {
        Ok(reply) => reply,
        Err(error) => return format!("host-link-deliver did not run: {error}"),
    };
    let exit = reply
        .status
        .code()
        .map_or_else(|| "signal".into(), |code| code.to_string());
    format!("host-link-deliver exit {exit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tick_past_its_delivery_window_keeps_the_alerts_queued() {
        let state = tempfile::tempdir().unwrap();
        let outbox = state.path().join("watchdog/outbox");
        fs::create_dir_all(&outbox).unwrap();
        let queued = outbox.join("00000000000000000001-worker-host-guest-1.json");
        fs::write(&queued, "{}").unwrap();
        deliver(state.path(), &mut Vec::new(), Instant::now()).unwrap();
        assert!(queued.exists());
    }
}
