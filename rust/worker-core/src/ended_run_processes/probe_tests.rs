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

pub(super) fn policy(apply: bool) -> Policy {
    let mut policy = Policy::fixture("/fixture/writers".into(), apply);
    policy.probes = vec![ProbeFolder {
        path: FOLDER.into(),
        born: 1015.0,
        changed: Some(1500.0),
        entries: Default::default(),
        removed: false,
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
pub(super) fn table() -> Snapshot {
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
    refused: bool,
    /// The folder check uses up what is left of the pass.
    stalls: bool,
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
    fn check_folder(&self, _: &ProbeFolder, end: Instant) -> io::Result<()> {
        if self.stalls {
            std::thread::sleep(end.saturating_duration_since(Instant::now()));
        }
        match self.refused {
            true => Err(io::Error::other("a process uses the folder")),
            false => Ok(()),
        }
    }
    fn remove_folder(&self, folder: &ProbeFolder, _: Instant) -> io::Result<()> {
        self.removed.borrow_mut().push(folder.path.clone());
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

/// A detached child outlives its folder: it is still ended, and nothing is left to remove.
#[test]
fn an_orphan_of_a_removed_probe_folder_is_ended() {
    let mut gone = policy(true);
    gone.probes[0].removed = true;
    // Resolve paths as the real policy does: the removed folder has none.
    gone.fixture_paths = false;
    let backend = Probes::default();
    let report = rows(&gone, &backend);
    assert_eq!(backend.sent.borrow().len(), 2, "{report:?}");
    assert!(backend.removed.borrow().is_empty(), "{report:?}");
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
        let reason = refusal(&other, &table(), &[]);
        let named = "probe process start time does not match its probe folder: ";
        assert!(reason.starts_with(named), "born {born}: {reason}");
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

    // A service's own process stays, although the user's manager is its parent.
    let mut served = table();
    for process in served.processes.values_mut() {
        process.cgroup = Some("/user.slice/user@.service/app.slice/fixture.service/payload".into());
    }
    assert_eq!(
        refusal(&whole, &served, &[]),
        "live supervising service cannot be excluded"
    );
    for process in served.processes.values_mut() {
        process.cgroup = Some("/user.slice/user@.service/app.slice/run-1.scope".into());
    }
    assert!(ownership::select(&whole, &served, &[], 30).is_ok());

    // One allowed member does not carry a sibling that works in a protected project.
    let mut sibling = table();
    sibling.processes.get_mut(&31).unwrap().cwd = Some(Path::new(FOLDER).join("basic-analysis"));
    assert_eq!(
        refusal(&whole, &sibling, &[]),
        "probe process works in a protected or unverifiable path"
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
    recent.probes[0].changed = Some(1950.0);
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
    // The listing stops with the budget of the pass.
    let spent = probes::folders(&base, Instant::now()).unwrap_err();
    assert_eq!(spent.kind(), io::ErrorKind::TimedOut);
    let listed: Vec<_> = probes::folders(&base, Instant::now() + Duration::from_secs(20))
        .unwrap()
        .into_iter()
        .map(|folder| folder.path)
        .collect();
    assert_eq!(listed, [probe]);
}

include!("probe_tests/folders.rs");

/// A check that ran out of time is no verdict on the folder, and the pass says so.
#[test]
fn a_budget_spent_on_the_last_folder_leaves_the_pass_incomplete() {
    let backend = Probes {
        stalls: true,
        refused: true,
        ..Probes::default()
    };
    let mut policy = policy(false);
    policy.probes[0].path = "/fixture/tmp/plangraph-leg-probe-empty".into();
    let end = Instant::now() + Duration::from_secs(1);
    let spent = pass(&policy, &backend, end, &mut |_| {}).unwrap_err();
    assert_eq!(spent.kind(), io::ErrorKind::TimedOut);
}

/// A report does not offer what the removal would refuse.
#[test]
fn a_report_names_the_refusal_instead_of_offering_the_folder() {
    let outcome = |refused| {
        let backend = Probes {
            refused,
            ..Probes::default()
        };
        let mut policy = policy(false);
        policy.probes[0].path = "/fixture/tmp/plangraph-leg-probe-empty".into();
        let report = rows(&policy, &backend);
        let row = report.iter().find(|row| row["probe_folder"].is_string());
        let row = row.unwrap_or_else(|| panic!("{report:?}"));
        (row["outcome"].clone(), row["reason"].clone())
    };
    assert_eq!(outcome(false).0, "would-remove");
    assert_eq!(
        outcome(true),
        ("protected".into(), "a process uses the folder".into())
    );
}
