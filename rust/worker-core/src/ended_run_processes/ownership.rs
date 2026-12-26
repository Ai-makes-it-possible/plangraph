//! Run and watcher ownership, group protection, and orphan admission.
use super::orphan::{orphan, watcher_unit};
use super::{
    check_time, probes,
    processes::{Process, Snapshot},
    Policy,
};
use crate::run::{
    record::{self, RunRecord},
    review_signal,
};
use serde_json::Value;
use std::{
    borrow::Cow,
    fs, io,
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(Debug)]
pub(super) struct Run {
    pub id: String,
    pub record: PathBuf,
    pub paths: Vec<PathBuf>,
    pub terminal: bool,
    pub activation: Option<(f64, f64)>,
    pub writers: Vec<(u32, u64)>,
    pub attempt: Option<Attempt>,
    pub boot: Option<String>,
}

#[derive(Debug)]
pub(super) struct Attempt {
    pid: u32,
    start: u64,
    group: u32,
    scope: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Selection {
    pub members: Vec<u32>,
    pub run: Option<String>,
    pub watcher: Option<PathBuf>,
    pub activation: Option<Activation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Activation {
    window: (u64, u64),
    writers: Vec<(u32, u64)>,
    boot: Option<String>,
}

impl Run {
    /// Carry the exact recorded activation through the final locked readback.
    fn key(&self) -> Option<Activation> {
        let (start, end) = self.activation?;
        Some(Activation {
            window: (start.to_bits(), end.to_bits()),
            writers: self.writers.clone(),
            boot: self.boot.clone(),
        })
    }
    /// Find a verified current attempt anchor, or corroborate an inherited activation.
    fn owns(&self, process: &Process, snapshot: &Snapshot, policy: &Policy) -> bool {
        if !self.in_activation(process, snapshot) {
            return false;
        }
        let direct = |p: &Process| {
            self.contains_path(p, policy)
                && (p.owner.as_deref() == Some(&self.record)
                    || self
                        .attempt
                        .as_ref()
                        .is_some_and(|attempt| attempt.anchors(p)))
        };
        direct(process)
            || ancestry(snapshot, process).any(|parent| {
                parent.stat.group == process.stat.group
                    && parent.stat.session == process.stat.session
                    && parent.cgroup == process.cgroup
                    && !parent.stat.exited()
                    && self.in_activation(parent, snapshot)
                    && direct(parent)
            })
    }

    /// Require the resolved process path to be inside a recorded checkout.
    fn contains_path(&self, process: &Process, policy: &Policy) -> bool {
        process
            .path(policy)
            .is_some_and(|path| self.paths.iter().any(|base| path.starts_with(base)))
    }

    /// Limit owner bindings to the recorded activation's lifetime and known group.
    fn in_activation(&self, process: &Process, snapshot: &Snapshot) -> bool {
        self.activation.is_some_and(|(start, end)| {
            let actual = snapshot.started(process);
            actual >= start && actual <= end
        }) && self.boot.as_ref().is_none_or(|boot| boot == &snapshot.boot)
            && self
                .attempt
                .as_ref()
                .is_none_or(|attempt| attempt.group == process.stat.group)
    }

    /// A terminal row releases process ownership only after all recorded writers exited.
    pub(super) fn released(&self, snapshot: &Snapshot) -> bool {
        self.terminal
            && self.activation.is_some_and(|(_, ended)| {
                ended
                    <= snapshot.boot_time
                        + snapshot.uptime_ticks as f64 / snapshot.ticks_per_second as f64
                        + 1.0
            })
            && !self.writers.is_empty()
            && self
                .writers
                .iter()
                .all(|&(pid, start)| match snapshot.processes.get(&pid) {
                    None => true,
                    Some(process) if process.stat.start == start => process.stat.exited(),
                    Some(_) => self.boot.as_ref() == Some(&snapshot.boot),
                })
    }
}

impl Attempt {
    /// A group number is usable only with a current start-tick or verified cgroup anchor.
    fn anchors(&self, process: &Process) -> bool {
        self.group == process.stat.group
            && ((self.pid == process.stat.pid && self.start == process.stat.start)
                || self
                    .scope
                    .as_ref()
                    .is_some_and(|scope| process.cgroup.as_ref() == Some(scope)))
    }
}

/// Read local direct-child run records using the spawner's own reader.
pub(super) fn runs(state: &Path, host: &str, end: Instant) -> io::Result<Vec<Run>> {
    let root = state.join("runs");
    let entries = match root.symlink_metadata() {
        Ok(meta) if meta.is_dir() && root.canonicalize()? == root => fs::read_dir(&root)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        _ => return Err(io::Error::other("run state directory is not canonical")),
    };
    let mut runs = Vec::new();
    for entry in entries {
        check_time(end)?;
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name.to_str().filter(|id| record::valid_run_id(id)) else {
            continue;
        };
        let path = entry.path().join("record.json");
        if !entry.file_type()?.is_dir() {
            return Err(io::Error::other(
                "run record unavailable or not a regular file",
            ));
        }
        let row = RunRecord::read_bounded(&path, 8 * 1024 * 1024)
            .map_err(|_| io::Error::other("unreadable run record"))?
            .to_value();
        if row["run_id"] != id {
            return Err(io::Error::other(
                "run directory and record identity mismatch",
            ));
        }
        if review_signal::is_origin_copy(&row) {
            continue;
        }
        let paths = crate::sweep_runs::paths(&row)
            .map_err(|_| io::Error::other("unusable run checkout evidence"))?;
        let (writers, identities_complete) = writer_identities(&row);
        let local = row["host"].as_str() == Some(host);
        if (!local || !identities_complete) && paths.is_empty() && writers.is_empty() {
            return Err(io::Error::other("cannot scope incomplete run ownership"));
        }
        runs.push(Run {
            id: id.into(),
            record: path,
            paths,
            terminal: local
                && identities_complete
                && row["status"]
                    .as_str()
                    .is_some_and(record::releases_ownership)
                && !crate::sweep_runs::pending_recovery(&row),
            activation: activation(&row),
            writers,
            attempt: attempt(&row["proc"]),
            boot: row["boot_id"].as_str().map(str::to_owned),
        });
    }
    Ok(runs)
}

/// The attempt PID is distinct from a writer identity in the legacy monitor record.
fn writer_identities(row: &Value) -> (Vec<(u32, u64)>, bool) {
    let mut writers = Vec::new();
    let mut complete = true;
    for (pid, start) in [
        ("pid", "pid_start"),
        ("supervisor_pid", "supervisor_pid_start"),
    ] {
        match identity(&row[pid], &row[start]) {
            Some(_)
                if pid == "pid"
                    && row["proc"]["pid"] == row[pid]
                    && row["proc"]["start_time"] == row[start]
                    && row["run_kind"] != "native-codex"
                    && identity(&row["supervisor_pid"], &row["supervisor_pid_start"]).is_some() => {
            }
            Some(value) => writers.push(value),
            None if row[pid].is_null()
                && row[start].is_null()
                && pid == "supervisor_pid"
                && row["run_kind"] != "native-codex" => {}
            None => complete = false,
        }
    }
    (writers, complete)
}

/// Decode a usable process identity without narrowing an arbitrary numeric record.
fn identity(pid: &Value, start: &Value) -> Option<(u32, u64)> {
    let pid = u32::try_from(pid.as_u64()?).ok().filter(|pid| *pid > 1)?;
    Some((pid, start.as_u64().filter(|start| *start > 0)?))
}

/// Use the queued time when the monitor updated its start time after launching.
fn activation(row: &Value) -> Option<(f64, f64)> {
    let start = row["queued_at"]
        .as_f64()
        .or_else(|| row["started"].as_f64())?;
    let end = row["ended"].as_f64()?;
    (start.is_finite() && end.is_finite() && start > 0.0 && end >= start).then_some((start, end))
}

/// Use only internally complete attempt evidence with a local cgroup path.
fn attempt(row: &Value) -> Option<Attempt> {
    let (pid, start) = identity(&row["pid"], &row["start_time"])?;
    let group = u32::try_from(row["pgid"].as_u64()?)
        .ok()
        .filter(|group| *group > 1)?;
    let scope = row["group"].as_str().and_then(|group| {
        let path = Path::new(group).strip_prefix("/sys/fs/cgroup").ok()?;
        (!path.as_os_str().is_empty()).then(|| Path::new("/").join(path))
    });
    Some(Attempt {
        pid,
        start,
        group,
        scope,
    })
}

/// Walk parent identities backward, refusing cycles and parents born later.
pub(super) fn ancestry<'a>(
    snapshot: &'a Snapshot,
    process: &'a Process,
) -> impl Iterator<Item = &'a Process> {
    let mut current = process;
    std::iter::from_fn(move || {
        let parent = snapshot.processes.get(&current.stat.parent)?;
        if parent.stat.pid <= 1
            || parent.stat.pid == current.stat.pid
            || parent.stat.start > current.stat.start
        {
            return None;
        }
        current = parent;
        Some(parent)
    })
    .take(snapshot.processes.len())
}

/// Scope a record to identities, their ancestry, a bound group or overlapping checkout paths.
fn touches(run: &Run, process: &Process, snapshot: &Snapshot, policy: &Policy) -> bool {
    let matching = |p: &Process| {
        p.owner.as_deref() == Some(&run.record)
            || run.writers.iter().any(|&(pid, _)| pid == p.stat.pid)
            || run
                .attempt
                .as_ref()
                .is_some_and(|attempt| attempt.anchors(p))
            || p.path(policy).is_some_and(|path| {
                run.paths
                    .iter()
                    .any(|checkout| path.starts_with(checkout) || checkout.starts_with(path))
            })
    };
    matching(process) || ancestry(snapshot, process).any(matching)
}

/// Verify every live member together before considering per-member signalling.
pub(super) fn select(
    policy: &Policy,
    snapshot: &Snapshot,
    runs: &[Run],
    group: u32,
) -> Result<Selection, Cow<'static, str>> {
    let members: Vec<_> = snapshot
        .processes
        .values()
        .filter(|p| p.stat.group == group && !p.stat.exited())
        .collect();
    let first = members.first().ok_or("already-exited")?;
    let self_process = snapshot.processes.get(&policy.self_pid);
    let blocked = |p: &Process| {
        p.stat.pid <= 1
            || p.stat.pid == policy.self_pid
            || self_process
                .is_some_and(|this| ancestry(snapshot, this).any(|a| a.stat.pid == p.stat.pid))
    };
    if members.iter().any(|p| {
        blocked(p)
            || p.stat.session != first.stat.session
            || p.cgroup != first.cgroup
            || !p.eligible_uid_namespace
            || p.interactive
            || ancestry(snapshot, p).any(|a| a.stat.session == p.stat.session && a.stat.tty != 0)
    }) || snapshot
        .processes
        .values()
        .any(|p| p.stat.session == first.stat.session && !p.stat.exited() && p.stat.tty != 0)
    {
        return Err("interactive or ambiguous process group".into());
    }
    let relevant: Vec<_> = runs
        .iter()
        .filter(|run| members.iter().any(|p| touches(run, p, snapshot, policy)))
        .collect();
    if let Some(folder) = policy.probe_of(&members) {
        return probes::select(policy, snapshot, &members, &relevant, folder);
    }
    let watcher = watcher_unit(first);
    if watcher.is_none()
        && first
            .cgroup
            .as_ref()
            .and_then(|path| path.extension())
            .is_some_and(|ext| ext == "service")
    {
        return Err("live supervising service cannot be excluded".into());
    }
    if let [run] = relevant.as_slice() {
        if !run.released(snapshot)
            || members.iter().any(|p| {
                p.owner.as_ref().is_some_and(|owner| owner != &run.record)
                    || !run.contains_path(p, policy)
                    || !run.in_activation(p, snapshot)
            })
        {
            return Err("run still owns the group or activation is uncertain".into());
        }
        if watcher.is_none() && members.iter().all(|p| run.owns(p, snapshot, policy)) {
            return Ok(selected(&members, Some(run), None));
        }
        let orphan = orphan(policy, snapshot, &members, watcher)?;
        return Ok(selected(&members, Some(run), orphan.watcher));
    }
    if !relevant.is_empty() || members.iter().any(|p| p.owner.is_some()) {
        return Err("conflicting or unknown run ownership".into());
    }
    Ok(orphan(policy, snapshot, &members, watcher)?)
}

/// Record only the members covered by this proof.
pub(super) fn selected(
    members: &[&Process],
    run: Option<&Run>,
    watcher: Option<PathBuf>,
) -> Selection {
    Selection {
        members: members.iter().map(|p| p.stat.pid).collect(),
        run: run.map(|run| run.id.clone()),
        activation: run.and_then(Run::key),
        watcher,
    }
}
