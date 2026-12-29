//! File-only local inventory and bounded SSH collection. Never starts agent runtimes.
use super::agent_view_journal::summary;
#[cfg(test)]
use super::agent_view_liveness::{Roster, Source};
use super::agent_view_projection::{complete, mark_stale, project_view};
use super::agent_view_remote::{carry, configured_hosts, keep_hosts, local_run_hosts, Computer};
#[cfg(test)]
use inventory::Inventory;
use pg_worker_core::resource_history::{self, harness, Frame};
use pg_worker_core::settings_receipt::{self, Receipt, FIELD, REGISTRY, SSH_OPTION};
use pg_worker_core::{host_projection::config_dir, hosts::HostRegistry, lockfile};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
#[path = "agent_view_inventory.rs"]
pub(super) mod inventory;

pub(super) fn read(path: &Path) -> io::Result<Value> {
    let value: Value = serde_json::from_slice(&fs::read(path)?)?;
    if !value.is_object() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected object",
        ));
    }
    Ok(value)
}
pub(super) fn why(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::NotFound => "missing",
        io::ErrorKind::PermissionDenied => "denied",
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => "invalid",
        io::ErrorKind::TimedOut => "timeout",
        _ => "unreadable",
    }
}
/// The records alone, on a computer where no agent runs.
#[cfg(test)]
fn local(home: &Path, state: &Path, host: &str, now: f64) -> Value {
    inventory::local(home, state, host, now, None)
}
/// Resolve the explicit inventory vocabulary or the shared host default.
fn scrub_words(home: &Path) -> PathBuf {
    std::env::var_os("PLANGRAPH_SCRUB_WORDS")
        .map(PathBuf::from)
        .or_else(|| pg_worker_core::writer_publish::default_scrub_words(Some(home)))
        .expect("an explicit home determines the default word list")
}
pub(super) fn clock() -> Result<f64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .map_err(|e| e.to_string())
}
/// `seconds` since the epoch in the collector's timestamp shape, to the whole second.
pub(super) fn stamp(seconds: f64) -> Result<String, String> {
    let time = chrono::DateTime::from_timestamp(seconds as i64, 0);
    let time = time.ok_or("system clock out of range")?;
    Ok(time.format("%Y-%m-%dT%H:%M:%SZ").to_string())
}
/// Publication step: the stored inventory is projected and masked again with the *current*
/// private-word list and the secret redactor, so an older file never bypasses either.
fn publish(home: &Path, words: &Path, out: &mut dyn Write) -> Result<(), String> {
    let stored = read(&home.join(harness::INVENTORY)).map_err(|e| e.to_string())?;
    if !stored["hosts"].is_array() {
        return Err("stored inventory has no hosts array".into());
    }
    let mut view = project_view(&stored);
    mark_stale(&mut view, clock()?);
    super::agent_view_projection::mask_words(&mut view, words);
    complete(&mut view);
    writeln!(out, "{view}").map_err(|e| e.to_string())
}
/// `agents-view`: collect, mask and print or store the inventory, or publish the stored one.
pub(crate) fn execute(args: Vec<String>, out: &mut dyn Write) -> Result<(), String> {
    if args.first().is_some_and(|s| s == "--help" || s == "-h") {
        return writeln!(
            out,
            "Usage: pg-spawnd agents-view [--json] [--write] [--local] [--state DIR] | --publish\n       pg-spawnd agents-view --local --json {SSH_OPTION} [--state DIR]"
        )
        .map_err(|e| e.to_string());
    }
    let mut seen = HashSet::new();
    let mut state_flag = None;
    let mut measure_until = None;
    let mut words = args.iter();
    while let Some(arg) = words.next() {
        if ![
            "--json",
            "--write",
            "--local",
            "--publish",
            "--state",
            "--measure",
            SSH_OPTION,
        ]
        .contains(&arg.as_str())
            || !seen.insert(arg.as_str())
        {
            return Err("unknown or duplicate flag".into());
        }
        if arg == "--state" {
            state_flag = Some(words.next().ok_or("missing --state value")?.as_str());
        }
        if arg == "--measure" {
            measure_until = Some(words.next().ok_or("missing --measure value")?);
        }
    }
    if seen.contains("--publish") && args.len() > 1 {
        return Err("--publish takes no other flag".into());
    }
    let local = seen.contains("--local");
    let writing = seen.contains("--write");
    let private = seen.contains(SSH_OPTION);
    if private && (writing || (measure_until.is_none() && !(local && seen.contains("--json")))) {
        return Err(format!(
            "{SSH_OPTION} requires --local --json for an SSH reply"
        ));
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or("missing home")?;
    if seen.contains("--publish") {
        return publish(&home, &scrub_words(&home), out);
    }
    let state = crate::state::resolve_state(state_flag, |key| std::env::var_os(key))?;
    if let Some(deadline) = measure_until {
        return super::agent_view_measure::report(&home, &state, deadline, private, out);
    }
    let host = std::env::var("HOSTNAME")
        .or_else(|_| fs::read_to_string("/etc/hostname").map(|s| s.trim().to_owned()))
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "unknown".into());
    let now = clock()?;
    let config = std::env::var_os("PLANGRAPH_OVERFLOW_HOSTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config/plangraph/overflow-hosts.json"));
    let admission = config_dir(&home).join(REGISTRY);
    let remote_registry = (!local)
        .then(|| HostRegistry::load(&admission).ok())
        .flatten();
    let me = Computer::read(&config, host, remote_registry);
    // The measurement runs while the rows are collected, here and on the other hosts.
    let measurement = super::agent_view_measure::start(&state, private || writing);
    let sessions = super::agent_view_harness::start(&home, now as i64);
    let running = super::agent_view_processes::running(&home);
    let (local, roles) = inventory::collect(&home, &state, &me.name, now, Some(running));
    let mut hosts = vec![local];
    let listed = std::thread::scope(|scope| {
        // Only a run that lists the configured hosts reads the configuration, once.
        let others = scope.spawn(|| {
            if !local {
                Some(configured_hosts(&config, &me))
            } else {
                writing.then(|| local_run_hosts(&config, &me))
            }
        });
        hosts[0][harness::SOURCE] = json!(sessions(roles));
        let (numbers, drive, late) = measurement.finish();
        super::agent_view_resources::enter(&mut hosts[0], numbers, drive, late);
        hosts[0]["last_contact_at"] = json!(stamp(clock()?)?);
        others
            .join()
            .map_err(|_| "host collection failed".to_owned())
    })?;
    let missing = matches!(listed, Some(None));
    hosts.extend(listed.flatten().into_iter().flatten());
    let started = stamp(now)?;
    for entry in hosts.iter_mut().filter(|entry| entry["readable"] == true) {
        entry["collected_at"] = json!(started);
    }
    let words = scrub_words(&home);
    let stored = home.join(harness::INVENTORY);
    let mut data = json!({"generated_at":started,"hosts":hosts});
    let received = chrono::Utc::now().timestamp();
    let current: Vec<_> = data["hosts"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|host| {
            host[FIELD]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|load| Receipt::decode(load, load["host"].as_str()?, received))
        })
        .collect();
    super::agent_view_projection::mask_words(&mut data, &words);
    let local_page = data["hosts"][0][harness::SOURCE].clone();
    let frame = writing.then(|| Frame::capture(now as i64, &data));
    // All collectors coordinate on the sibling lock, which survives atomic replacement.
    let lock = if writing {
        fs::create_dir_all(home.join(".local/state/plangraph")).map_err(|e| e.to_string())?;
        Some(
            lockfile::lock_private(&stored.with_extension("lock"), Duration::from_secs(5))
                .map_err(|e| format!("agents-view inventory lock: {e}"))?,
        )
    } else {
        None
    };
    let previous = read(&stored).unwrap_or_default();
    let broken_config = keep_hosts(&mut data, &previous, missing, &me);
    if writing {
        let hosts = data["hosts"].as_array().expect("collected hosts");
        if let Err(error) = harness::Inbox::record(&home.join(harness::INBOX), hosts, now as i64) {
            eprintln!(
                "agents-view: harness inbox could not be recorded ({})",
                error.kind()
            );
        }
    }
    if broken_config || !local {
        carry(&mut data, &previous);
    }
    crate::agent_view_waits::keep_parents(&mut data, &previous);
    mark_stale(&mut data, now);
    // Whatever is derived from a row or a host is derived first; the mask comes last.
    let mut projected = project_view(&data);
    if !local_page.is_null() && local && seen.contains("--json") && !writing {
        projected["hosts"][0][harness::SOURCE] = local_page;
    }
    super::agent_view_projection::mask_words(&mut projected, &words);
    complete(&mut projected);
    if let Some(registry) = (private || writing)
        .then(|| HostRegistry::load(&admission).ok())
        .flatten()
    {
        // Another writer may have answered while this collector waited to read the file.
        let merged_at = chrono::Utc::now().timestamp();
        let resolve = |load: Receipt| load.resolved(&registry);
        let old = writing
            .then_some(&previous)
            .into_iter()
            .flat_map(|data| settings_receipt::inventory(data, merged_at))
            .filter_map(resolve);
        let loads = settings_receipt::history(old, current.into_iter().filter_map(resolve));
        if !loads.is_empty() {
            projected[FIELD] = json!(loads);
        }
    }
    let mut data = projected;
    if writing {
        pg_worker_core::run::record_io::atomic_write_private(&stored, data.to_string().as_bytes())
            .map_err(|e| e.to_string())?;
        drop(lock);
        if let Some(frame) = frame {
            if let Err(error) =
                resource_history::record(&stored.with_file_name(resource_history::FILE), frame)
            {
                eprintln!(
                    "agents-view: resource history could not be recorded ({})",
                    error.kind()
                );
            }
        }
    }
    if !private {
        data.as_object_mut()
            .expect("projected inventory")
            .remove(FIELD);
    }
    writeln!(
        out,
        "{}",
        if seen.contains("--json") {
            data.to_string()
        } else if writing {
            // The unit's journal: the inventory itself is in the file.
            summary(&data)
        } else {
            serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?
        }
    )
    .map_err(|e| e.to_string())
}
#[cfg(test)]
#[path = "agent_view_tests.rs"]
mod tests;
