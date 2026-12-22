//! Aged orphan provenance and verified watcher pipeline membership.
use super::{
    ownership::{ancestry, selected, Selection},
    processes::{Process, Snapshot},
    Policy,
};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Identify only the service namespace reserved by the watcher launcher.
pub(super) fn watcher_unit(process: &Process) -> Option<&str> {
    let name = process.cgroup.as_ref()?.file_name()?.to_str()?;
    let id = name.strip_prefix("pg-watcher-")?.strip_suffix(".service")?;
    (id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(name)
}

#[derive(Deserialize)]
struct WatcherRequest {
    argv: Vec<String>,
    cwd: PathBuf,
    unit: String,
}

#[derive(Deserialize)]
struct WatcherResult {
    #[serde(rename = "code")]
    _code: i32,
}

/// Require the writer's durable completion receipt for the exact watcher unit and request.
fn watcher_receipt(policy: &Policy, directory: &Path, unit: &str) -> Option<WatcherRequest> {
    if !policy.enrolled(directory) {
        return None;
    }
    let read = |name| {
        let path = directory.join(name);
        let meta = path.symlink_metadata().ok()?;
        (meta.is_file() && meta.len() <= 65536)
            .then(|| fs::read_to_string(path).ok())
            .flatten()
    };
    let request: WatcherRequest = toml::from_str(&read("request.toml")?).ok()?;
    let _: WatcherResult = toml::from_str(&read("result.toml")?).ok()?;
    (!request.argv.is_empty()
        && policy.enrolled(&request.cwd)
        && request.unit == unit.strip_suffix(".service")?)
    .then_some(request)
}

/// Resolve a watcher request from its runner or an enclosing, explicitly enrolled job directory.
fn settled_watcher(policy: &Policy, anchor: &Process, unit: &str) -> Option<PathBuf> {
    if anchor.program() == "plangraph" && anchor.argv.get(1)? == "watcher-run" {
        let directory = PathBuf::from(anchor.argv.get(2)?);
        return watcher_receipt(policy, &directory, unit).map(|_| directory);
    }
    let followed = anchor.follow_path()?;
    if !policy.enrolled(followed) {
        return None;
    }
    let mut receipt = None;
    for parent in anchor
        .cwd
        .as_deref()?
        .ancestors()
        .take_while(|path| policy.enrolled(path))
        .take(8)
    {
        let watchers = parent.join("watchers");
        if !policy.enrolled(&watchers) {
            continue;
        }
        for (index, entry) in fs::read_dir(watchers).ok()?.enumerate() {
            if index >= 64 {
                return None;
            }
            let directory = entry.ok()?.path();
            if let Some(request) = watcher_receipt(policy, &directory, unit) {
                if request.cwd != anchor.cwd.as_deref()? || receipt.is_some() {
                    return None;
                }
                receipt = Some(directory);
            }
        }
    }
    receipt
}

/// Require a qualified orphan anchor and a path or proven same-group pipe for every member.
pub(super) fn orphan(
    policy: &Policy,
    snapshot: &Snapshot,
    members: &[&Process],
    watcher: Option<&str>,
) -> Result<Selection, &'static str> {
    for anchor in members.iter().copied().filter(|p| {
        p.stat.parent == 1 && p.path(policy).is_some() && snapshot.older_than(p, policy.min_age)
    }) {
        let (receipt, outbox) = if let Some(unit) = watcher {
            let Some(receipt) = settled_watcher(policy, anchor, unit) else {
                continue;
            };
            (Some(receipt), None)
        } else {
            let Some(proof) = policy.orphans.iter().find(|proof| {
                proof.boot == snapshot.boot
                    && proof.pid == anchor.stat.pid
                    && proof.start_ticks == anchor.stat.start
            }) else {
                continue;
            };
            if !matches!(
                anchor.program(),
                "bwrap" | "codex" | "tail" | "rg" | "find" | "pytest" | "du"
            ) {
                continue;
            }
            (None, proof.outbox.as_deref())
        };
        let pipe_anchor = members.iter().copied().find(|p| {
            let follow = p.follow_path().filter(|path| policy.enrolled(path));
            p.output_pipe.is_some()
                && follow.is_some()
                && (follow == outbox
                    || (receipt.is_some()
                        && (p.stat.pid == anchor.stat.pid
                            || ancestry(snapshot, p)
                                .any(|ancestor| ancestor.stat.pid == anchor.stat.pid))))
        });
        let pipe_pair = |p: &Process| {
            pipe_anchor.is_some_and(|tail| {
                tail.stat.pid == p.stat.pid
                    || (p.program() == "grep"
                        && p.path(policy).is_some()
                        && p.input_pipe.is_some()
                        && p.input_pipe == tail.output_pipe)
            })
        };
        if members.iter().all(|p| {
            if matches!(p.program(), "tail" | "grep") {
                return pipe_pair(p);
            }
            p.path(policy).is_some()
                && (p.stat.pid == anchor.stat.pid
                    || ancestry(snapshot, p).any(|ancestor| ancestor.stat.pid == anchor.stat.pid))
        }) && pipe_anchor.is_none_or(|_| {
            members
                .iter()
                .any(|p| p.program() == "grep" && pipe_pair(p))
        }) {
            return Ok(selected(members, None, receipt));
        }
    }
    Err("orphan age, provenance or watcher result unavailable")
}
