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

/// The last probe folder a listing with time to spare finds under `root`.
fn list(root: &Path) -> ProbeFolder {
    let end = Instant::now() + Duration::from_secs(20);
    probes::folders(root, end).unwrap().pop().unwrap()
}

fn real_folder() -> (tempfile::TempDir, ProbeFolder, Linux) {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let state = base.join("state");
    std::fs::create_dir(base.join("plangraph-leg-probe-real")).unwrap();
    record_io::ensure_private_dir(&state).unwrap();
    let backend = Linux {
        state,
        host: "fixture".into(),
    };
    let folder = list(&base);
    (root, folder, backend)
}

fn remove(backend: &Linux, folder: &ProbeFolder) -> io::Result<()> {
    backend.remove_folder(folder, Instant::now() + Duration::from_secs(20))
}

#[test]
fn the_real_removal_refuses_a_folder_a_process_works_in_or_holds_open() {
    let (_root, folder, backend) = real_folder();
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .current_dir(&folder.path)
        .spawn()
        .unwrap();
    let refused = remove(&backend, &folder);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(refused.is_err() && folder.path.is_dir());

    // A file held open counts, although no process works in the folder.
    let held = folder.path.join("log");
    std::fs::write(&held, "").unwrap();
    let folder = list(folder.path.parent().unwrap());
    let open = std::fs::File::open(&held).unwrap();
    let refused = remove(&backend, &folder).unwrap_err();
    assert_eq!(refused.to_string(), "a process uses the folder");
    drop(open);

    remove(&backend, &folder).unwrap();
    assert!(!folder.path.exists());
    let journal = std::fs::read_to_string(backend.state.join("cleanup.ndjson")).unwrap();
    assert!(journal.contains("leg-probe-folder"), "{journal}");
}

#[test]
fn the_real_removal_refuses_a_nested_protected_project() {
    let (_root, folder, backend) = real_folder();
    std::fs::create_dir_all(folder.path.join("output/basic-analysis")).unwrap();
    let folder = list(folder.path.parent().unwrap());
    let refused = remove(&backend, &folder).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
    assert!(folder.path.join("output/basic-analysis").is_dir());
}

/// A bare clone under a neutral name is known by its origin.
#[test]
fn the_real_removal_refuses_a_nested_bare_repository_of_a_protected_project() {
    let (_root, folder, backend) = real_folder();
    let bare = folder.path.join("output/mirror");
    std::fs::create_dir_all(&bare).unwrap();
    crate::git::git(&bare, &["init", "--bare", "--quiet"]).unwrap();
    let origin = [
        "config",
        "remote.origin.url",
        "/elsewhere/basic-analysis.git",
    ];
    crate::git::git(&bare, &origin).unwrap();
    let folder = list(folder.path.parent().unwrap());
    let refused = remove(&backend, &folder).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
    assert!(bare.join("HEAD").is_file());
}

#[test]
fn the_real_removal_refuses_another_or_a_changed_folder_under_the_listed_name() {
    let (_root, folder, backend) = real_folder();
    let base = folder.path.parent().unwrap().to_owned();
    // The listed folder lives on elsewhere, so the replacement cannot take its inode.
    std::fs::rename(&folder.path, folder.path.with_file_name("moved")).unwrap();
    std::fs::create_dir(&folder.path).unwrap();
    let refused = remove(&backend, &folder).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "the folder changed since it was listed"
    );

    // Output written into an existing subfolder leaves the folder's own time as it was.
    std::fs::create_dir(folder.path.join("output")).unwrap();
    let folder = list(&base);
    let own = folder.path.metadata().unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(50));
    std::fs::write(folder.path.join("output/late"), "").unwrap();
    assert_eq!(folder.path.metadata().unwrap().modified().unwrap(), own);
    let refused = remove(&backend, &folder).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "the folder changed since it was listed"
    );
    assert!(folder.path.join("output/late").is_file());
    // A new listing counts that write as the latest change of the folder.
    assert!(list(&base).changed > folder.changed);
}

fn set_time(path: &Path, time: std::time::SystemTime) {
    std::fs::File::open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

fn modified(path: &Path) -> std::time::SystemTime {
    path.metadata().unwrap().modified().unwrap()
}

/// A rewrite in place that puts the old time back, as a copy that keeps times does.
#[test]
fn the_real_removal_refuses_an_overwrite_that_keeps_the_old_time() {
    let (_root, folder, backend) = real_folder();
    let base = folder.path.parent().unwrap().to_owned();
    let output = folder.path.join("output");
    std::fs::write(&output, "listed").unwrap();
    let folder = list(&base);
    let old = modified(&output);
    // The change time comes from a clock of a few milliseconds' grain.
    std::thread::sleep(Duration::from_millis(50));
    std::fs::write(&output, "edited").unwrap();
    set_time(&output, old);
    // The newest time in the tree is still the listed one.
    assert_eq!(list(&base).changed, folder.changed);
    let refused = remove(&backend, &folder).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "the folder changed since it was listed"
    );
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "edited");
}

/// Another file of the same size under the name, with the old times on it and on its folder.
#[test]
fn a_replaced_file_that_kept_the_old_times_changes_the_listed_folder() {
    let (_root, folder, _backend) = real_folder();
    let base = folder.path.parent().unwrap().to_owned();
    let output = folder.path.join("output");
    std::fs::write(&output, "listed").unwrap();
    let folder = list(&base);
    let (old, own) = (modified(&output), modified(&folder.path));
    let fresh = folder.path.join("fresh");
    std::fs::write(&fresh, "edited").unwrap();
    set_time(&fresh, old);
    std::fs::rename(&fresh, &output).unwrap();
    set_time(&folder.path, own);
    assert_eq!(list(&base).changed, folder.changed);
    assert!(!folder.unchanged(Instant::now() + Duration::from_secs(20)));
}

/// Another directory takes the name between the folder's first reading and the scan of its tree.
#[test]
fn a_directory_swapped_in_before_the_scan_is_not_listed() {
    let (_root, folder, _backend) = real_folder();
    let first = folder.path.symlink_metadata().unwrap();
    // The first one lives on elsewhere, so the replacement cannot take its inode.
    std::fs::rename(&folder.path, folder.path.with_file_name("moved")).unwrap();
    std::fs::create_dir(&folder.path).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    let listed = ProbeFolder::listed(folder.path.clone(), &first, false, end);
    assert!(listed.is_none(), "{listed:?}");
}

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
