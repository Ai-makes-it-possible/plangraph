//! Orphans and leftover folders of leg probes, on synthetic process tables.
use super::probes::{self, ProbeFolder};
use super::*;
use ownership::Run;
use processes::{Process, Snapshot};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const FOLDER: &str = "/fixture/tmp/plangraph-leg-probe-one";

fn policy(apply: bool) -> Policy {
    let mut policy = Policy::fixture("/fixture/writers".into(), apply);
    policy.probes = vec![ProbeFolder {
        path: FOLDER.into(),
        born: 1015.0,
        changed: 1500.0,
    }];
    policy
}

/// A process inside the probe folder that started 1020 s after the epoch of the fixture.
fn process(pid: u32, parent: u32) -> Process {
    let mut process = Process::fixture(pid, parent, FOLDER.into(), "/unused".into());
    process.owner = None;
    process.argv = vec!["opencode".into()];
    process
}

/// An orphaned probe child with its own child; the fixture clock stands at 2000 s.
fn table() -> Snapshot {
    Snapshot {
        processes: BTreeMap::from([(30, process(30, 1)), (31, process(31, 30))]),
        boot: "fixture-boot".into(),
        boot_time: 1000.0,
        uptime_ticks: 10000,
        ticks_per_second: 10,
    }
}

fn run(terminal: bool) -> Run {
    Run {
        id: "run-probe".into(),
        record: "/fixture/state/runs/run-probe/record.json".into(),
        paths: vec![FOLDER.into()],
        terminal,
        activation: Some((1016.0, 1200.0)),
        writers: vec![(20, 100)],
        attempt: None,
        boot: None,
    }
}

#[derive(Default)]
struct Probes {
    sent: RefCell<Vec<(u32, i32)>>,
    departed: RefCell<BTreeSet<u32>>,
    removed: RefCell<Vec<PathBuf>>,
    runs: Vec<bool>,
}

impl Backend for Probes {
    type Pin = Member;
    type Locks = ();

    fn snapshot(&self, _: Instant) -> io::Result<Snapshot> {
        let mut table = table();
        let departed = self.departed.borrow();
        table.processes.retain(|pid, _| !departed.contains(pid));
        // The kernel hands the children of a departed process to init.
        for process in table.processes.values_mut() {
            if departed.contains(&process.stat.parent) {
                process.stat.parent = 1;
            }
        }
        Ok(table)
    }
    fn runs(&self, _: Instant) -> io::Result<Vec<Run>> {
        Ok(self.runs.iter().map(|&terminal| run(terminal)).collect())
    }
    fn lock_run(&self, _: &str) -> io::Result<()> {
        Ok(())
    }
    fn pin(&self, member: Member) -> io::Result<Member> {
        Ok(member)
    }
    fn send(&self, pin: &Member, signal: i32) -> io::Result<()> {
        self.sent.borrow_mut().push((pin.pid, signal));
        self.departed.borrow_mut().insert(pin.pid);
        Ok(())
    }
    fn exited(&self, pin: &Member) -> io::Result<bool> {
        Ok(self.departed.borrow().contains(&pin.pid))
    }
    fn pause(&self, _: Duration) {}
    fn remove_folder(&self, folder: &Path) -> io::Result<()> {
        self.removed.borrow_mut().push(folder.into());
        Ok(())
    }
}

fn rows(policy: &Policy, backend: &Probes) -> Vec<serde_json::Value> {
    let mut rows = Vec::new();
    pass(
        policy,
        backend,
        Instant::now() + Duration::from_secs(1),
        &mut |row| rows.push(row),
    )
    .unwrap();
    rows
}

#[test]
fn an_orphan_of_a_finished_probe_is_ended_and_its_folder_removed() {
    for runs in [vec![], vec![true]] {
        let backend = Probes {
            runs,
            ..Probes::default()
        };
        let report = rows(&policy(false), &backend);
        assert_eq!(
            report
                .iter()
                .filter(|r| r["outcome"] == "would-stop")
                .count(),
            2,
            "{report:?}"
        );
        assert!(backend.sent.borrow().is_empty());
        assert!(backend.removed.borrow().is_empty());

        let applied = rows(&policy(true), &backend);
        assert_eq!(
            *backend.sent.borrow(),
            [(30, libc::SIGTERM), (31, libc::SIGTERM)],
            "{applied:?}"
        );
        assert_eq!(*backend.removed.borrow(), [PathBuf::from(FOLDER)]);
        assert!(
            applied.iter().any(
                |r| r["outcome"] == "removed" && r["probe_folder"] == "plangraph-leg-probe-one"
            ),
            "{applied:?}"
        );
    }
}

#[test]
fn a_probe_process_stays_without_proof_that_it_is_an_orphan_of_ours() {
    let refusal = |policy: &Policy, table: &Snapshot, runs: &[Run]| {
        ownership::select(policy, table, runs, 30).unwrap_err()
    };
    let whole = policy(true);
    assert_eq!(
        ownership::select(&whole, &table(), &[], 30)
            .unwrap()
            .members,
        [30, 31]
    );

    let mut launched = table();
    let mut prober = process(10, 1);
    prober.cwd = Some("/elsewhere".into());
    prober.stat.group = 10;
    launched.processes.insert(10, prober);
    launched.processes.get_mut(&30).unwrap().stat.parent = 10;
    assert_eq!(
        refusal(&whole, &launched, &[]),
        "probe process still has a live parent"
    );
    // A user service manager that adopted the orphan is no launcher.
    launched.processes.get_mut(&10).unwrap().argv = vec!["/usr/lib/systemd/systemd".into()];
    assert!(ownership::select(&whole, &launched, &[], 30).is_ok());

    for born in [1030.0, 900.0] {
        let mut other = policy(true);
        other.probes[0].born = born;
        assert_eq!(
            refusal(&other, &table(), &[]),
            "probe process start time does not match its probe folder",
            "born {born}"
        );
    }

    let mut wandered = table();
    wandered.processes.get_mut(&31).unwrap().cwd = Some("/fixture/writers/lane".into());
    assert_eq!(
        refusal(&whole, &wandered, &[]),
        "probe process works outside its probe folder"
    );

    assert_eq!(
        refusal(&whole, &table(), &[run(false)]),
        "run still owns the group or activation is uncertain"
    );

    let mut claimed = table();
    claimed.processes.get_mut(&31).unwrap().owner = Some("/fixture/other/record.json".into());
    assert_eq!(
        refusal(&whole, &claimed, &[]),
        "conflicting or unknown run ownership"
    );

    let mut young = policy(true);
    young.min_age = 5000;
    assert_eq!(refusal(&young, &table(), &[]), "probe process is too young");
}

#[test]
fn a_probe_folder_stays_while_recent_used_or_owned() {
    let decide = |policy: &Policy, table: Snapshot, runs: &[Run]| {
        probes::keeps(policy, &table, runs, &policy.probes[0])
    };
    let empty = || {
        let mut table = table();
        table.processes.clear();
        table
    };
    let whole = policy(true);
    assert_eq!(decide(&whole, empty(), &[run(true)]), None);

    let mut recent = policy(true);
    recent.probes[0].changed = 1950.0;
    assert_eq!(
        decide(&recent, empty(), &[]),
        Some("probe folder is recent")
    );

    let mut named = table();
    for process in named.processes.values_mut() {
        process.cwd = Some("/elsewhere".into());
    }
    named.processes.get_mut(&31).unwrap().argv =
        vec!["tail".into(), format!("{FOLDER}/log").into()];
    assert_eq!(decide(&whole, named, &[]), Some("a process still uses it"));
    assert_eq!(
        decide(&whole, table(), &[]),
        Some("a process still uses it")
    );
    assert_eq!(
        decide(&whole, empty(), &[run(false)]),
        Some("a run still owns it")
    );
}

#[test]
fn only_real_folders_with_the_probe_prefix_are_listed() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let probe = base.join("plangraph-leg-probe-real");
    std::fs::create_dir(&probe).unwrap();
    std::fs::create_dir(base.join("other-folder")).unwrap();
    std::fs::write(base.join("plangraph-leg-probe-file"), "").unwrap();
    std::os::unix::fs::symlink(
        base.join("other-folder"),
        base.join("plangraph-leg-probe-link"),
    )
    .unwrap();
    let listed: Vec<_> = probes::folders(&base)
        .into_iter()
        .map(|folder| folder.path)
        .collect();
    assert_eq!(listed, [probe]);
}

#[test]
fn the_real_removal_refuses_a_folder_a_process_works_in() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let folder = base.join("plangraph-leg-probe-real");
    let state = base.join("state");
    std::fs::create_dir(&folder).unwrap();
    record_io::ensure_private_dir(&state).unwrap();
    let backend = Linux {
        state: state.clone(),
        host: "fixture".into(),
    };
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .current_dir(&folder)
        .spawn()
        .unwrap();
    let refused = backend.remove_folder(&folder);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(refused.is_err() && folder.is_dir());

    backend.remove_folder(&folder).unwrap();
    assert!(!folder.exists());
    let journal = std::fs::read_to_string(state.join("cleanup.ndjson")).unwrap();
    assert!(journal.contains("leg-probe-folder"), "{journal}");
}
