use super::*;
use ownership::Run;
use processes::{Process, Snapshot};
use std::{collections::BTreeMap, path::PathBuf};

#[path = "safety_tests.rs"]
mod safety;

/// Model a departed writer and a sandbox with a search child in its process group.
fn fixture() -> (Policy, Snapshot, Vec<Run>) {
    let root = PathBuf::from("/fixture/writers");
    let checkout = root.join("lane");
    let owner = PathBuf::from("/fixture/state/runs/run-fixture/record.json");
    let run = Run {
        id: "run-fixture".into(),
        record: owner.clone(),
        paths: vec![checkout.clone()],
        terminal: true,
        activation: Some((1000.0, 2000.0)),
        writers: vec![(20, 100)],
        attempt: None,
        boot: None,
    };
    let process = |pid, parent| Process::fixture(pid, parent, checkout.clone(), owner.clone());
    let snapshot = Snapshot {
        processes: BTreeMap::from([(30, process(30, 1)), (31, process(31, 30))]),
        boot: "fixture-boot".into(),
        boot_time: 1000.0,
        uptime_ticks: 10000,
        ticks_per_second: 10,
    };
    (Policy::fixture(root, true), snapshot, vec![run])
}

/// Recorded owner evidence binds each member, including an aged orphaned sandbox.
#[test]
fn stops_ended_run_with_children() {
    let (policy, snapshot, runs) = fixture();
    let selected = ownership::select(&policy, &snapshot, &runs, 30).unwrap();
    assert_eq!(selected.run.as_deref(), Some("run-fixture"));
    assert_eq!(selected.members, [30, 31]);
}

/// An unsettled or interactive group cannot use the ended-run route.
#[test]
fn keeps_protected_or_ambiguous_processes() {
    let (policy, mut snapshot, mut runs) = fixture();
    runs[0].terminal = false;
    assert!(ownership::select(&policy, &snapshot, &runs, 30).is_err());
    runs[0].terminal = true;
    snapshot.processes.get_mut(&31).unwrap().stat.tty = 9;
    assert!(ownership::select(&policy, &snapshot, &runs, 30).is_err());
    snapshot.processes.get_mut(&31).unwrap().stat.tty = 0;
    snapshot.processes.get_mut(&31).unwrap().cwd = Some("/elsewhere".into());
    assert!(ownership::select(&policy, &snapshot, &runs, 30).is_err());
    snapshot.processes.get_mut(&31).unwrap().cwd = Some(runs[0].paths[0].clone());
    snapshot.processes.get_mut(&31).unwrap().owner =
        Some(runs[0].record.with_file_name("unknown-record.json"));
    assert_eq!(
        ownership::select(&policy, &snapshot, &runs, 30).unwrap_err(),
        "run still owns the group or activation is uncertain"
    );
    assert_eq!(
        ownership::select(&policy, &snapshot, &[], 30).unwrap_err(),
        "conflicting or unknown run ownership"
    );
    snapshot
        .processes
        .get_mut(&31)
        .unwrap()
        .eligible_uid_namespace = false;
    assert_eq!(
        ownership::select(&policy, &snapshot, &runs, 30).unwrap_err(),
        "interactive or ambiguous process group"
    );
}

use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    io,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Signals {
    sent: RefCell<Vec<(u32, i32)>>,
    departed: RefCell<BTreeSet<u32>>,
    immediate_exit: bool,
    fail_on: Option<u32>,
    veto_after: Option<usize>,
    reads: Cell<usize>,
    holds_lock: bool,
    report_only: bool,
}

impl Backend for Signals {
    type Pin = Member;
    type Locks = ();

    /// Provide a fresh process snapshot for each authority readback.
    fn snapshot(&self, _: Instant) -> io::Result<Snapshot> {
        let (_, mut snapshot, _) = fixture();
        snapshot
            .processes
            .retain(|pid, _| !self.departed.borrow().contains(pid));
        if self
            .veto_after
            .is_some_and(|limit| self.reads.get() >= limit)
        {
            if let Some(child) = snapshot.processes.get_mut(&31) {
                child.stat.group = 32;
                child.stat.start += 1;
                child.interactive = true;
            }
        }
        self.reads.set(self.reads.get() + 1);
        Ok(snapshot)
    }

    /// Return the record associated with the tested activation.
    fn runs(&self, _: Instant) -> io::Result<Vec<Run>> {
        Ok(fixture().2)
    }

    /// Simulate an acquired or held writer transition lock.
    fn lock_run(&self, _: &str) -> io::Result<()> {
        assert!(!self.report_only, "report mode acquired a writer lock");
        if self.holds_lock {
            Err(io::Error::other("held"))
        } else {
            Ok(())
        }
    }

    /// Preserve the exact identity in lieu of a kernel pidfd.
    fn pin(&self, member: Member) -> io::Result<Member> {
        assert!(!self.report_only, "report mode pinned a process");
        if self.fail_on == Some(member.pid) {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Ok(member)
    }

    /// Record a signal and optionally model immediate departure.
    fn send(&self, pin: &Member, signal: i32) -> io::Result<()> {
        self.sent.borrow_mut().push((pin.pid, signal));
        if self.immediate_exit {
            self.departed.borrow_mut().insert(pin.pid);
        }
        Ok(())
    }

    /// Confirm exit only for fixture processes that actually departed.
    fn exited(&self, pin: &Member) -> io::Result<bool> {
        Ok(self.departed.borrow().contains(&pin.pid))
    }

    /// Let the bounded fixture grace elapse without a real signal.
    fn pause(&self, duration: Duration) {
        std::thread::sleep(duration);
    }

    /// These fixtures list no probe folder.
    fn check_folder(&self, _: &probes::ProbeFolder, _: Instant) -> io::Result<()> {
        unreachable!("no probe folder in this fixture")
    }

    fn remove_folder(&self, _: &probes::ProbeFolder, _: Instant) -> io::Result<()> {
        unreachable!("no probe folder in this fixture")
    }
}

/// Report and apply use the same selection, with signals and confirmation only in apply.
#[test]
fn report_and_apply_use_the_same_members() {
    for apply_mode in [false, true] {
        let (mut policy, _, _) = fixture();
        policy.apply = apply_mode;
        let backend = Signals {
            immediate_exit: true,
            report_only: !apply_mode,
            ..Signals::default()
        };
        let mut events = Vec::new();
        pass(
            &policy,
            &backend,
            Instant::now() + Duration::from_secs(1),
            &mut |row| events.push(row),
        )
        .unwrap();
        if apply_mode {
            assert_eq!(
                *backend.sent.borrow(),
                [(30, libc::SIGTERM), (31, libc::SIGTERM)]
            );
        } else {
            assert!(backend.sent.borrow().is_empty());
        }
        let outcome = if apply_mode { "stopped" } else { "would-stop" };
        let selected: Vec<_> = events
            .iter()
            .filter(|row| row["outcome"] == outcome)
            .collect();
        assert_eq!(selected.len(), 2, "{events:?}");
        for (row, pid) in selected.into_iter().zip([30, 31]) {
            let process = &row["process"];
            assert_eq!(process["pid"], pid);
            assert_eq!(process["run_id"], "run-fixture");
            assert!(process["argv_head"].is_string());
            assert!(process["age_secs"].is_number());
        }
    }
}

/// A lock, changed group or unavailable pidfd cannot generate a false stopped outcome.
#[test]
fn rechecks_authority_before_each_signal() {
    let (policy, _, _) = fixture();
    for backend in [
        Signals {
            holds_lock: true,
            ..Signals::default()
        },
        Signals {
            fail_on: Some(31),
            ..Signals::default()
        },
        Signals {
            veto_after: Some(1),
            ..Signals::default()
        },
    ] {
        let mut events = Vec::new();
        pass(
            &policy,
            &backend,
            Instant::now() + Duration::from_millis(60),
            &mut |row| events.push(row),
        )
        .unwrap();
        let sent = backend.sent.borrow();
        assert!(sent
            .iter()
            .all(|&(pid, signal)| pid != 31 && signal == libc::SIGTERM));
        assert!(
            !events.iter().any(|row| row["outcome"] == "stopped"),
            "{events:?}"
        );
        assert!(
            events
                .iter()
                .any(|row| matches!(row["outcome"].as_str(), Some("deferred" | "signal-error"))),
            "{events:?}"
        );
    }
}

/// A force signal repeats ownership and identity checks even after a successful TERM.
#[test]
fn force_signal_requires_fresh_member() {
    let (policy, snapshot, runs) = fixture();
    let selection = ownership::select(&policy, &snapshot, &runs, 30).unwrap();
    let process = &snapshot.processes[&31];
    let group_identities = Arc::new(
        selection
            .members
            .iter()
            .map(|pid| snapshot.processes[pid].member())
            .collect(),
    );
    let plan = Plan {
        member: process.member(),
        event: event(process, &snapshot, selection.run.clone()),
        selection: Arc::new(selection),
        group_identities,
    };
    for changed in [false, true] {
        let backend = Signals {
            veto_after: changed.then_some(0),
            ..Signals::default()
        };
        let mut events = Vec::new();
        assert_eq!(
            send(
                &policy,
                &backend,
                &plan,
                &plan.member,
                Instant::now() + Duration::from_secs(1),
                libc::SIGKILL,
                &mut |row| events.push(row),
            ),
            !changed,
        );
        assert_eq!(backend.sent.borrow().len(), usize::from(!changed));
        assert!(!events.iter().any(|row| row["outcome"] == "stopped"));
    }
}

/// Operator-attested legacy pipelines require an old PPID-1 tail and its exact pipe object.
#[test]
fn stops_old_orphan_watcher_pipeline() {
    let (mut policy, mut snapshot, _) = fixture();
    let outbox = policy.roots[0].join("lane/outbox");
    let pipe = PathBuf::from("pipe:[123]");
    let tail = snapshot.processes.get_mut(&30).unwrap();
    tail.argv = vec!["tail".into(), "--follow".into(), outbox.as_os_str().into()];
    tail.output_pipe = Some(pipe.clone());
    tail.owner = None;
    let grep = snapshot.processes.get_mut(&31).unwrap();
    grep.argv = vec!["grep".into(), "done".into()];
    grep.input_pipe = Some(pipe);
    grep.owner = None;
    policy.orphans.push(OrphanEnrollment {
        boot: snapshot.boot.clone(),
        pid: 30,
        start_ticks: 200,
        outbox: Some(outbox),
    });
    let selected = ownership::select(&policy, &snapshot, &[], 30).unwrap();
    assert_eq!(selected.members, [30, 31]);
    assert!(selected.run.is_none());
    let old_uptime = snapshot.uptime_ticks;
    snapshot.uptime_ticks = 200 + policy.min_age * snapshot.ticks_per_second;
    assert!(ownership::select(&policy, &snapshot, &[], 30).is_err());
    snapshot.uptime_ticks -= 1;
    assert!(ownership::select(&policy, &snapshot, &[], 30).is_err());
    snapshot.uptime_ticks = 199;
    assert_eq!(snapshot.age(&snapshot.processes[&30]), 0);
    snapshot.uptime_ticks = old_uptime;
    snapshot.processes.get_mut(&31).unwrap().input_pipe = Some("pipe:[999]".into());
    assert!(ownership::select(&policy, &snapshot, &[], 30).is_err());
}

/// A detached watcher remains protected until its request has a valid result.
#[test]
fn settled_watcher_requires_a_completed_local_request() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let checkout = root.join("lane");
    let receipt = checkout.join("watchers/one");
    std::fs::create_dir_all(&receipt).unwrap();
    let policy = Policy::fixture(root, true);
    let (_, mut snapshot, _) = fixture();
    let unit = format!("pg-watcher-{}", "a".repeat(16));
    let cgroup = PathBuf::from(format!("/user.slice/{unit}.service"));
    let outbox = checkout.join("outbox");
    for row in snapshot.processes.values_mut() {
        row.owner = None;
        row.cwd = Some(checkout.clone());
        row.cgroup = Some(cgroup.clone());
    }
    let pipe = PathBuf::from("pipe:[124]");
    let tail = snapshot.processes.get_mut(&30).unwrap();
    tail.argv = vec!["tail".into(), "-f".into(), outbox.into_os_string()];
    tail.output_pipe = Some(pipe.clone());
    let grep = snapshot.processes.get_mut(&31).unwrap();
    grep.argv = vec!["grep".into(), "done".into()];
    grep.input_pipe = Some(pipe);

    let mut request = toml::toml! {
        argv = ["tail", "-f", "outbox"]
    };
    request.insert("unit".into(), toml::Value::String(unit));
    request.insert(
        "cwd".into(),
        toml::Value::String(checkout.to_str().unwrap().into()),
    );
    std::fs::write(
        receipt.join("request.toml"),
        toml::to_string(&request).unwrap(),
    )
    .unwrap();
    assert!(ownership::select(&policy, &snapshot, &[], 30).is_err());
    std::fs::write(receipt.join("result.toml"), "code = 0\n").unwrap();
    let selection = ownership::select(&policy, &snapshot, &[], 30).unwrap();
    assert_eq!(selection.members, [30, 31]);
    assert_eq!(selection.watcher, Some(receipt));
}

/// A historical search can use exact enrollment while still respecting recorded writer liveness.
#[test]
fn enrolled_search_preserves_live_run_veto() {
    let (mut policy, mut snapshot, mut runs) = fixture();
    snapshot.processes.remove(&31);
    let search = snapshot.processes.get_mut(&30).unwrap();
    search.argv = vec!["rg".into()];
    search.owner = None;
    let identity = search.member();
    assert!(ownership::select(&policy, &snapshot, &runs, 30).is_err());
    policy.orphans.push(OrphanEnrollment {
        boot: snapshot.boot.clone(),
        pid: identity.pid,
        start_ticks: identity.start_time,
        outbox: None,
    });
    let chosen = ownership::select(&policy, &snapshot, &runs, 30).unwrap();
    assert_eq!(chosen.members, [30]);
    assert_eq!(chosen.run.as_deref(), Some("run-fixture"));
    runs[0].terminal = false;
    assert!(ownership::select(&policy, &snapshot, &runs, 30).is_err());
}

/// A process that ends between the open and the read of its stat file counts as gone.
#[test]
fn a_process_that_ends_during_the_read_has_vanished() {
    use std::io::Read;
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let mut stat = std::fs::File::open(format!("/proc/{}/stat", child.id())).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    let error = stat.read_to_end(&mut Vec::new()).unwrap_err();
    assert!(processes::vanished(&error), "{error:?}");
    assert!(!processes::vanished(&io::Error::from_raw_os_error(
        libc::EACCES
    )));
}
