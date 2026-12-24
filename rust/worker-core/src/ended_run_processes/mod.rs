//! Report or stop proven abandoned process groups from the scheduled host hygiene service.
mod arguments;
mod backend;
mod orphan;
mod ownership;
mod policy;
mod processes;
#[cfg(test)]
mod tests;

use crate::{
    cleanup_policy, host_link, lockfile,
    run::{group_member::Member, record_io},
};
use backend::{Backend, Linux};
use ownership::Selection;
#[cfg(test)]
use policy::OrphanEnrollment;
use policy::Policy;
use processes::{process_gone, Process, Snapshot};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

const PASS: Duration = Duration::from_secs(30);
const TERM_GRACE: Duration = Duration::from_secs(5);
const KILL_READBACK: Duration = Duration::from_millis(500);

struct ProcDir<'a> {
    path: &'a Path,
    #[cfg(test)]
    fault: Option<(&'a str, i32)>,
}

impl<'a> ProcDir<'a> {
    /// Bind all reads for a process to its directory.
    fn new(path: &'a Path) -> Self {
        Self {
            path,
            #[cfg(test)]
            fault: None,
        }
    }

    /// Read one part of the process snapshot, with optional fault injection in tests.
    fn read<T>(&self, field: &str, read: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
        #[cfg(test)]
        if let Some((_, code)) = self.fault.filter(|(failed, _)| *failed == field) {
            return Err(io::Error::from_raw_os_error(code));
        }
        read(&self.path.join(field))
    }
}

/// Keep expensive reads and signalling inside the bounded pass.
fn check_time(end: Instant) -> io::Result<()> {
    if Instant::now() >= end {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "process reaper budget exhausted",
        ))
    } else {
        Ok(())
    }
}

#[derive(Serialize)]
struct Event {
    pid: u32,
    age_secs: u64,
    argv_head: String,
    run_id: Option<String>,
}

impl Event {
    /// Emit one bounded, escaped intent or disposition without argument contents.
    fn emit(&self, output: &mut impl FnMut(Value), outcome: &str, reason: Option<&str>) {
        output(json!({"outcome": outcome, "reason": reason, "process": self}));
    }
}

struct Plan {
    member: Member,
    selection: Arc<Selection>,
    group_identities: Arc<Vec<Member>>,
    event: Event,
}

/// Render a bounded executable basename without exposing paths or other arguments.
fn event(process: &Process, snapshot: &Snapshot, run: Option<String>) -> Event {
    Event {
        pid: process.stat.pid,
        age_secs: snapshot.age(process),
        argv_head: process.program().chars().take(96).collect(),
        run_id: run,
    }
}

/// Select once for reporting and pin only members which apply can still authorize.
fn pass(
    policy: &Policy,
    backend: &impl Backend,
    end: Instant,
    output: &mut impl FnMut(Value),
) -> io::Result<()> {
    let snapshot = backend.snapshot(end)?;
    let runs = backend.runs(end)?;
    let groups: BTreeSet<_> = snapshot
        .processes
        .values()
        .filter(|p| !p.stat.exited() && p.path(policy).is_some())
        .map(|p| p.stat.group)
        .collect();
    let mut plans = Vec::new();
    for group in groups {
        check_time(end)?;
        match ownership::select(policy, &snapshot, &runs, group) {
            Ok(selection) => {
                let group_identities = Arc::new(
                    selection
                        .members
                        .iter()
                        .map(|pid| snapshot.processes[pid].member())
                        .collect(),
                );
                let selection = Arc::new(selection);
                for pid in &selection.members {
                    let process = &snapshot.processes[pid];
                    let event = event(process, &snapshot, selection.run.clone());
                    if policy.apply {
                        plans.push(Plan {
                            member: process.member(),
                            selection: Arc::clone(&selection),
                            group_identities: Arc::clone(&group_identities),
                            event,
                        });
                    } else {
                        event.emit(output, "would-stop", None);
                    }
                }
            }
            Err(reason) => {
                for process in snapshot.processes.values().filter(|p| {
                    p.stat.group == group && !p.stat.exited() && p.path(policy).is_some()
                }) {
                    event(process, &snapshot, None).emit(output, "protected", Some(reason));
                }
            }
        }
    }
    apply(policy, backend, end, output, plans)
}

/// Refresh full group protection after pinning, before either signal.
fn confirm(policy: &Policy, backend: &impl Backend, plan: &Plan, end: Instant) -> io::Result<()> {
    check_time(end)?;
    let snapshot = backend.snapshot(end)?;
    let Some(process) = snapshot.processes.get(&plan.member.pid) else {
        return Err(io::Error::from(io::ErrorKind::NotFound));
    };
    if process.member() != plan.member || process.stat.exited() {
        return Err(io::Error::other("process identity or group changed"));
    }
    let runs = backend.runs(end)?;
    let selected =
        ownership::select(policy, &snapshot, &runs, plan.member.group).map_err(io::Error::other)?;
    if selected.run != plan.selection.run
        || selected.watcher != plan.selection.watcher
        || selected.activation != plan.selection.activation
        || selected.members.iter().any(|pid| {
            !plan
                .group_identities
                .contains(&snapshot.processes[pid].member())
        })
        || !selected.members.contains(&plan.member.pid)
    {
        return Err(io::Error::other("group membership or ownership changed"));
    }
    check_time(end)
}

/// Send TERM for selected members with held run locks, then recheck survivors before KILL.
fn apply<B: Backend>(
    policy: &Policy,
    backend: &B,
    end: Instant,
    output: &mut impl FnMut(Value),
    plans: Vec<Plan>,
) -> io::Result<()> {
    let mut locks = BTreeMap::new();
    let mut pending = Vec::new();
    for plan in plans {
        if check_time(end).is_err() {
            plan.event
                .emit(output, "deferred", Some("process reaper budget exhausted"));
            continue;
        }
        if let Some(id) = &plan.selection.run {
            if locks
                .entry(id.clone())
                .or_insert_with(|| backend.lock_run(id))
                .is_err()
            {
                plan.event.emit(
                    output,
                    "deferred",
                    Some("writer transition lock unavailable or held"),
                );
                continue;
            }
        }
        let pin = match backend.pin(plan.member) {
            Ok(pin) => pin,
            Err(error) if process_gone(&error) => {
                plan.event.emit(output, "already-exited", None);
                continue;
            }
            Err(_) => {
                plan.event.emit(
                    output,
                    "signal-error",
                    Some("could not pin process identity"),
                );
                continue;
            }
        };
        if send(policy, backend, &plan, &pin, end, libc::SIGTERM, output) {
            pending.push((plan, pin));
        }
    }
    wait(
        backend,
        &mut pending,
        end.min(Instant::now() + TERM_GRACE),
        output,
    );
    pending.retain(|(plan, pin)| send(policy, backend, plan, pin, end, libc::SIGKILL, output));
    wait(
        backend,
        &mut pending,
        end.min(Instant::now() + KILL_READBACK),
        output,
    );
    for (plan, _) in pending {
        plan.event
            .emit(output, "deferred", Some("exit remains unconfirmed"));
    }
    Ok(())
}

/// Emit intent only after revalidation, and record any refusal or unsuccessful signal.
fn send<B: Backend>(
    policy: &Policy,
    backend: &B,
    plan: &Plan,
    pin: &B::Pin,
    end: Instant,
    signal: i32,
    output: &mut impl FnMut(Value),
) -> bool {
    if let Err(error) = confirm(policy, backend, plan, end) {
        if signal == libc::SIGKILL && backend.exited(pin).is_ok_and(|exited| exited) {
            plan.event.emit(output, "stopped", None);
        } else if process_gone(&error) {
            plan.event.emit(output, "already-exited", None);
        } else {
            plan.event.emit(
                output,
                "deferred",
                Some("current group or run authority unavailable"),
            );
        }
        return false;
    }
    let name = if signal == libc::SIGTERM {
        "TERM"
    } else {
        "KILL"
    };
    plan.event.emit(output, "intent", Some(name));
    if backend.send(pin, signal).is_err() {
        plan.event.emit(output, "signal-error", Some(name));
        return false;
    }
    true
}

/// Wait for the shared deadline and confirm exit using each pinned kernel identity.
fn wait<B: Backend>(
    backend: &B,
    pending: &mut Vec<(Plan, B::Pin)>,
    end: Instant,
    output: &mut impl FnMut(Value),
) {
    loop {
        pending.retain(|(plan, pin)| {
            if backend.exited(pin).is_ok_and(|exited| exited) {
                plan.event.emit(output, "stopped", None);
                false
            } else {
                true
            }
        });
        let remaining = end.saturating_duration_since(Instant::now());
        if pending.is_empty() || remaining.is_zero() {
            break;
        }
        backend.pause(remaining.min(Duration::from_millis(50)));
    }
}

/// Run the Linux process pass independently from filesystem apply and journal its results.
pub fn run(mut output: impl FnMut(Value)) -> io::Result<()> {
    let result: io::Result<()> = (|| {
        let end = Instant::now() + PASS;
        let policy = Policy::load()?;
        output(
            json!({"mode": if policy.apply { "apply" } else { "report" },
            "outcome": if policy.roots.is_empty() { "disabled" } else { "started" }}),
        );
        if policy.roots.is_empty() {
            return Ok(());
        }
        let state = cleanup_policy::site_state()?;
        let _lock = if policy.apply {
            record_io::ensure_private_dir(&state)?;
            Some(
                lockfile::try_lock(&state.join("ended-run-processes.lock"))
                    .map_err(io::Error::other)?
                    .ok_or_else(|| io::Error::other("another process reaper is applying"))?,
            )
        } else {
            None
        };
        let backend = Linux {
            state: state.canonicalize()?,
            host: host_link::disk_hygiene_alert_host()?,
        };
        pass(&policy, &backend, end, &mut output)?;
        output(json!({"outcome": "complete"}));
        Ok(())
    })();
    if let Err(ref error) = result {
        output(json!({"outcome": "incomplete", "reason": error.to_string()}));
    }
    result
}

/// Exercise the per-process read boundary for each kernel file and the directory itself.
#[test]
fn process_reads_skip_disappearance_and_propagate_denials() {
    use std::{fs, os::unix::fs::symlink};

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    // SAFETY: geteuid takes no arguments.
    let uid = unsafe { libc::geteuid() };
    fs::create_dir(dir.join("ns")).unwrap();
    fs::create_dir(dir.join("fd")).unwrap();
    let stat = format!("123 (fixture) S 1 123 123 {}123", "0 ".repeat(15));
    let status = format!("Uid:\t{uid}\t{uid}\t{uid}\t{uid}\n");
    for (file, contents) in [
        ("ns/pid", ""),
        ("stat", &stat),
        ("status", &status),
        ("cmdline", "fixture\0"),
        ("environ", ""),
        ("cgroup", ""),
    ] {
        fs::write(dir.join(file), contents).unwrap();
    }
    symlink(&dir, dir.join("cwd")).unwrap();
    symlink("pipe:[1]", dir.join("fd/0")).unwrap();
    symlink("pipe:[2]", dir.join("fd/1")).unwrap();
    let namespace = fs::metadata(dir.join("ns/pid")).unwrap();
    let mut proc = ProcDir::new(&dir);
    let baseline = processes::read_process(&proc, 123, &namespace, uid)
        .unwrap()
        .unwrap();
    assert!(baseline.eligible_uid_namespace);
    assert_eq!(baseline.input_pipe.as_deref(), Some(Path::new("pipe:[1]")));
    assert_eq!(baseline.output_pipe.as_deref(), Some(Path::new("pipe:[2]")));

    for field in [
        "", "stat", "ns/pid", "status", "cmdline", "cwd", "environ", "cgroup", "fd/0", "fd/1",
    ] {
        let mut read = |code| {
            proc.fault = Some((field, code));
            processes::read_process(&proc, 123, &namespace, uid)
        };
        assert!(read(libc::ESRCH).unwrap().is_none(), "{field}");
        let denied = read(libc::EACCES).err().unwrap();
        assert_eq!(denied.raw_os_error(), Some(libc::EACCES), "{field}");
        match (field, read(libc::ENOENT).unwrap()) {
            ("fd/0", Some(row)) => assert!(row.eligible_uid_namespace && row.input_pipe.is_none()),
            ("fd/1", Some(row)) => assert!(row.eligible_uid_namespace && row.output_pipe.is_none()),
            (_, None) if !field.starts_with("fd/") => (),
            _ => panic!("unexpected ENOENT result for {field}"),
        }
    }
}
