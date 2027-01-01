use super::*;
use std::os::unix::fs::symlink;

const DAY: u64 = 86_400;

struct Fixture {
    _tmp: tempfile::TempDir,
    state: PathBuf,
    pins: PathBuf,
    repo: PathBuf,
    /// The final head of every run: on an origin ref of `repo`.
    head: String,
}

/// A repository with one commit that a remote-tracking ref holds.
fn placed_repo(path: &Path) -> String {
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(path)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    fs::create_dir_all(path).unwrap();
    git(&["init", "-q"]);
    git(&["commit", "-q", "--allow-empty", "-m", "head"]);
    let head = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/lane", &head]);
    head
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let state = root.join("state");
    fs::create_dir_all(state.join("runs")).unwrap();
    let repo = root.join("plangraph");
    let head = placed_repo(&repo);
    let pins = root.join("pins.json");
    fs::write(&pins, "[]").unwrap();
    Fixture {
        _tmp: tmp,
        state,
        pins,
        repo,
        head,
    }
}

fn old(path: &Path) {
    let time = SystemTime::now() - Duration::from_secs(30 * DAY);
    let file = fs::File::open(path).unwrap();
    file.set_times(fs::FileTimes::new().set_modified(time))
        .unwrap();
}

fn age_tree(path: &Path) {
    let meta = path.symlink_metadata().unwrap();
    if meta.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            age_tree(&entry.unwrap().path());
        }
    }
    if !meta.is_symlink() {
        old(path);
    }
}

/// A run folder with every kind of file, all untouched for thirty days.
fn run(fixture: &Fixture, id: &str, record: serde_json::Value) -> PathBuf {
    let dir = fixture.state.join("runs").join(id);
    for name in BUILD_OUTPUT {
        let target = dir.join(name).join("debug");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("blob.rlib"), vec![7u8; 4096]).unwrap();
    }
    fs::create_dir_all(dir.join("worktree/src")).unwrap();
    fs::write(dir.join("worktree/src/main.rs"), "fn main() {}").unwrap();
    fs::create_dir(dir.join("scratch")).unwrap();
    fs::write(dir.join("scratch/keep.txt"), "unknown").unwrap();
    for (name, size) in [
        ("native.log", 1000),
        ("stderr.log", 10),
        ("live.log", 20),
        ("claude-stream.jsonl", 30),
        ("ledger.jsonl", 40),
        ("native-request.json", 50),
        ("keeper.delivered", 5),
        ("extra.log", 60),
    ] {
        fs::write(dir.join(name), vec![b'x'; size]).unwrap();
    }
    fs::write(dir.join("record.json"), record.to_string()).unwrap();
    age_tree(&dir);
    dir
}

fn terminal(fixture: &Fixture, days_ago: u64) -> serde_json::Value {
    let ended = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        - (days_ago * DAY) as f64;
    serde_json::json!({
        "status": "failed",
        "repo": fixture.repo,
        "final_head": fixture.head,
        "item_key": "plangraph:SOME-ITEM",
        "ended": ended,
    })
}

fn pass(fixture: &Fixture, apply: bool) -> (Report, BTreeMap<u64, u64>) {
    pass_with(fixture, apply, Default::default())
}

fn pass_with(
    fixture: &Fixture,
    apply: bool,
    processes: HygieneInventory,
) -> (Report, BTreeMap<u64, u64>) {
    let mut report = Report {
        dry_run: !apply,
        ..Report::default()
    };
    let mut freed = BTreeMap::new();
    let pass = Pass {
        state: &fixture.state,
        pins: &fixture.pins,
        now: SystemTime::now(),
        end: Instant::now() + Duration::from_secs(60),
        apply,
        force: false,
        unlink: &|| true,
        referenced_by_unit: &|_| Ok(false),
    };
    sweep(
        &pass,
        &|_| Ok(processes_clone(&processes)),
        &mut report,
        &mut freed,
    );
    (report, freed)
}

fn processes_clone(source: &HygieneInventory) -> HygieneInventory {
    let mut copy = HygieneInventory::default();
    copy.open_paths = source.open_paths.clone();
    copy
}

/// The lines that name a removal: the pass also ends with a per-host total.
fn removals(report: &Report) -> Vec<&String> {
    let named = |line: &&String| line.starts_with("removed ") || line.starts_with("would-remove ");
    report.actions.iter().filter(named).collect()
}

/// Every listed path is present.
fn all_present(run: &Path) -> bool {
    BUILD_OUTPUT.iter().all(|name| run.join(name).exists())
}

/// Nothing outside the listed paths may go.
fn unlisted_kept(run: &Path) {
    for name in [
        "record.json",
        "ledger.jsonl",
        "live.log",
        "claude-stream.jsonl",
        "native-request.json",
        "keeper.delivered",
        "native.log",
        "stderr.log",
        "extra.log",
        "scratch/keep.txt",
        "worktree/src/main.rs",
    ] {
        assert!(run.join(name).exists(), "{name} was removed");
    }
}

#[test]
fn an_old_terminal_run_loses_only_its_build_output_and_keeps_its_logs() {
    let fixture = fixture();
    let dir = run(&fixture, "run-old", terminal(&fixture, 10));
    let (report, freed) = pass(&fixture, true);
    for name in BUILD_OUTPUT {
        assert!(!dir.join(name).exists(), "{name} stayed: {report:?}");
    }
    unlisted_kept(&dir);
    assert_eq!(removals(&report).len(), 3, "{report:?}");
    assert!(report.freed_bytes >= 3 * 4096, "{report:?}");
    assert_eq!(freed.values().sum::<u64>(), report.freed_bytes);
    let journal = fs::read_to_string(fixture.state.join("cleanup.ndjson")).unwrap();
    assert!(journal.contains("finished-run-output"));
}

#[test]
fn a_dry_run_names_the_bytes_and_removes_nothing() {
    let fixture = fixture();
    let dir = run(&fixture, "run-old", terminal(&fixture, 10));
    let (report, freed) = pass(&fixture, false);
    assert!(all_present(&dir));
    unlisted_kept(&dir);
    assert_eq!(removals(&report).len(), 3, "{report:?}");
    assert!(report
        .actions
        .iter()
        .all(|line| !line.starts_with("removed ")));
    assert!(freed.is_empty() && report.freed_bytes == 0);
}

#[test]
fn a_young_terminal_run_is_kept() {
    let fixture = fixture();
    let dir = run(&fixture, "run-young", terminal(&fixture, 2));
    let (report, _) = pass(&fixture, true);
    assert!(all_present(&dir), "{report:?}");
    assert!(report.actions.is_empty());
}

#[test]
fn a_running_run_is_kept() {
    let fixture = fixture();
    let mut record = terminal(&fixture, 10);
    record["status"] = "running".into();
    let dir = run(&fixture, "run-live", record);
    let (report, _) = pass(&fixture, true);
    assert!(all_present(&dir), "{report:?}");
}

#[test]
fn a_protected_project_is_kept_by_repository_item_key_or_any_record_text() {
    let fixture = fixture();
    let protected = fixture.repo.with_file_name("basic-analysis");
    fs::create_dir(&protected).unwrap();
    let mut by_repo = terminal(&fixture, 10);
    by_repo["repo"] = protected.to_str().unwrap().into();
    let mut by_key = terminal(&fixture, 10);
    by_key["item_key"] = "basic_analysis:X".into();
    let mut by_text = terminal(&fixture, 10);
    by_text["note"] = "from Basic-Analysis".into();
    let dirs = [
        run(&fixture, "run-repo", by_repo),
        run(&fixture, "run-key", by_key),
        run(&fixture, "run-text", by_text),
    ];
    for apply in [false, true] {
        let (report, _) = pass(&fixture, apply);
        assert!(report.actions.is_empty(), "{report:?}");
    }
    assert!(dirs.iter().all(|dir| all_present(dir)));
}

#[test]
fn an_unreadable_record_or_project_keeps_the_run_and_the_pass_counts_them() {
    let fixture = fixture();
    let mut no_project = terminal(&fixture, 10);
    no_project.as_object_mut().unwrap().remove("repo");
    no_project.as_object_mut().unwrap().remove("item_key");
    let mut relative = terminal(&fixture, 10);
    relative["repo"] = "plangraph".into();
    let mut unknown = terminal(&fixture, 10);
    unknown["status"] = "not-a-status".into();
    let broken = run(&fixture, "run-broken", terminal(&fixture, 10));
    fs::write(broken.join("record.json"), "{").unwrap();
    let missing = run(&fixture, "run-missing", terminal(&fixture, 10));
    fs::remove_file(missing.join("record.json")).unwrap();
    let dirs = [
        run(&fixture, "run-noproject", no_project),
        run(&fixture, "run-relative", relative),
        run(&fixture, "run-unknown", unknown),
        broken,
        missing,
    ];
    let (report, _) = pass(&fixture, true);
    assert!(dirs.iter().all(|dir| all_present(dir)), "{report:?}");
    assert!(report.actions.is_empty());
    assert_eq!(report.skipped.len(), 4, "{report:?}");
    assert!(report
        .skipped
        .contains(&"2 terminal runs older than seven days kept: project cannot be read".into()));
}

#[test]
fn a_run_without_a_repository_takes_its_project_from_an_unambiguous_item_key() {
    let fixture = fixture();
    let keyed = |keys: serde_json::Value| {
        let mut record = terminal(&fixture, 10);
        record.as_object_mut().unwrap().remove("repo");
        record.as_object_mut().unwrap().remove("item_key");
        record.as_object_mut().unwrap().remove("final_head");
        for (name, value) in keys.as_object().unwrap() {
            record[name] = value.clone();
        }
        record
    };
    let one = run(
        &fixture,
        "run-one",
        keyed(serde_json::json!({"item_key": "plangraph:A"})),
    );
    let many = run(
        &fixture,
        "run-many",
        keyed(serde_json::json!({"item_keys": ["plangraph:A", "plangraph:B"]})),
    );
    let mixed = run(
        &fixture,
        "run-mixed",
        keyed(serde_json::json!({"item_key": "plangraph:A", "item_keys": ["server:B"]})),
    );
    let bare = run(
        &fixture,
        "run-bare",
        keyed(serde_json::json!({"item_key": "no-colon"})),
    );
    // Without a repository the run's own checkout answers for its head.
    for dir in [&one, &many] {
        let head = placed_repo(&dir.join("worktree"));
        let path = dir.join("record.json");
        let mut record: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        record["final_head"] = head.into();
        fs::write(&path, record.to_string()).unwrap();
        old(&path);
    }
    let (report, _) = pass(&fixture, true);
    assert!(!one.join(BUILD_OUTPUT[0]).exists(), "{report:?}");
    assert!(!many.join(BUILD_OUTPUT[0]).exists(), "{report:?}");
    assert!(all_present(&mixed) && all_present(&bare), "{report:?}");
    assert!(report
        .skipped
        .contains(&"2 terminal runs older than seven days kept: project cannot be read".into()));
}

#[test]
fn a_symlink_is_never_followed_or_removed() {
    let fixture = fixture();
    let dir = run(&fixture, "run-links", terminal(&fixture, 10));
    let outside = fixture.state.join("outside");
    fs::create_dir_all(outside.join("target")).unwrap();
    fs::write(outside.join("target/keep"), "outside").unwrap();
    fs::remove_dir_all(dir.join("worktree/rust")).unwrap();
    symlink(&outside, dir.join("worktree/rust")).unwrap();
    fs::remove_dir_all(dir.join("worktree/target")).unwrap();
    symlink(outside.join("target"), dir.join("worktree/target")).unwrap();
    let (report, _) = pass(&fixture, true);
    assert!(outside.join("target/keep").exists(), "{report:?}");
    for name in ["worktree/rust", "worktree/target"] {
        assert!(dir.join(name).symlink_metadata().unwrap().is_symlink());
    }
    assert!(report.actions.is_empty(), "{report:?}");
}

#[test]
fn a_symlinked_run_folder_is_skipped() {
    let fixture = fixture();
    let real = run(&fixture, "run-real", terminal(&fixture, 10));
    let moved = fixture.state.join("moved");
    fs::rename(&real, &moved).unwrap();
    symlink(&moved, fixture.state.join("runs/run-link")).unwrap();
    let (report, _) = pass(&fixture, true);
    assert!(all_present(&moved), "{report:?}");
}

#[test]
fn a_file_a_process_holds_open_or_that_changed_lately_is_kept() {
    let fixture = fixture();
    let dir = run(&fixture, "run-busy", terminal(&fixture, 10));
    let mut processes = HygieneInventory::default();
    processes.open_paths.insert(
        dir.join(BUILD_OUTPUT[2])
            .join("debug/blob.rlib")
            .into_os_string()
            .into_encoded_bytes(),
    );
    let (report, _) = pass_with(&fixture, true, processes);
    assert!(all_present(&dir), "{report:?}");
    assert!(report
        .skipped
        .iter()
        .any(|line| line.contains("process inventory protects run")));
    let fresh = run(&fixture, "run-fresh", terminal(&fixture, 10));
    fs::write(fresh.join(BUILD_OUTPUT[0]).join("debug/new"), "written now").unwrap();
    fs::remove_dir_all(&dir).unwrap();
    let (report, _) = pass(&fixture, true);
    assert!(fresh.join(BUILD_OUTPUT[0]).exists(), "{report:?}");
    assert!(!fresh.join(BUILD_OUTPUT[1]).exists());
    assert!(!fresh.join(BUILD_OUTPUT[2]).exists());
}

#[test]
fn a_run_without_an_end_time_ages_by_its_record() {
    let fixture = fixture();
    let mut record = terminal(&fixture, 10);
    record.as_object_mut().unwrap().remove("ended");
    let dir = run(&fixture, "run-noend", record);
    let (report, _) = pass(&fixture, true);
    assert!(!dir.join(BUILD_OUTPUT[0]).exists(), "{report:?}");
    fs::create_dir_all(dir.join(BUILD_OUTPUT[0])).unwrap();
    fs::write(dir.join(BUILD_OUTPUT[0]).join("again"), "again").unwrap();
    old(&dir.join(BUILD_OUTPUT[0]).join("again"));
    old(&dir.join(BUILD_OUTPUT[0]));
    let mut young = terminal(&fixture, 10);
    young.as_object_mut().unwrap().remove("ended");
    fs::write(dir.join("record.json"), young.to_string()).unwrap();
    let (report, _) = pass(&fixture, true);
    assert!(dir.join(BUILD_OUTPUT[0]).exists(), "{report:?}");
}

#[test]
fn the_name_list_holds_only_build_output_of_the_runs_own_checkout() {
    assert!(BUILD_OUTPUT
        .iter()
        .all(|path| path.ends_with("target") && path.starts_with("worktree/")));
}

/// The stage itself calls the step: a pass over a state folder frees the build output.
#[test]
fn the_finished_runs_stage_calls_the_step() {
    let fixture = fixture();
    let dir = run(&fixture, "run-stage", terminal(&fixture, 10));
    let (report, _) = crate::disk_hygiene::sweep_finished_runs_with_units(
        &fixture.state,
        &fixture.pins,
        SystemTime::now(),
        Instant::now() + Duration::from_secs(60),
        true,
        |_| Ok(Default::default()),
        &[],
        |_| Ok(false),
        &|| true,
    )
    .unwrap();
    assert!(!dir.join(BUILD_OUTPUT[2]).exists(), "{report:?}");
    unlisted_kept(&dir);
    assert!(report.freed_bytes >= 3 * 4096);
}

/// A terminal run with the listed output and both tool homes.
fn run_with_homes(fixture: &Fixture, id: &str, record: serde_json::Value) -> PathBuf {
    let dir = run(fixture, id, record);
    for name in SANDBOX_HOMES {
        fs::create_dir_all(dir.join(name).join("cache")).unwrap();
        fs::write(dir.join(name).join("cache/blob"), vec![1u8; 2048]).unwrap();
    }
    age_tree(&dir);
    dir
}

#[test]
fn the_tool_homes_go_with_the_build_output_of_a_placed_run() {
    let fixture = fixture();
    let dir = run_with_homes(&fixture, "run-homes", terminal(&fixture, 10));
    let (report, _) = pass(&fixture, true);
    for name in SANDBOX_HOMES {
        assert!(!dir.join(name).exists(), "{name} stayed: {report:?}");
    }
    assert_eq!(removals(&report).len(), 5, "{report:?}");
    unlisted_kept(&dir);
}

#[test]
fn a_run_whose_final_head_is_not_on_an_origin_ref_keeps_everything_and_is_counted() {
    let fixture = fixture();
    let mut without = terminal(&fixture, 10);
    without.as_object_mut().unwrap().remove("final_head");
    let mut unknown = terminal(&fixture, 10);
    unknown["final_head"] = "0".repeat(40).into();
    let none = run_with_homes(&fixture, "run-none", without);
    let missing = run_with_homes(&fixture, "run-unknown", unknown);
    let (report, _) = pass(&fixture, true);
    for dir in [&none, &missing] {
        assert!(all_present(dir), "{report:?}");
        assert!(SANDBOX_HOMES.iter().all(|name| dir.join(name).exists()));
    }
    assert!(removals(&report).is_empty(), "{report:?}");
    assert!(report.skipped.contains(
        &"2 terminal runs older than seven days kept: final head is not on an origin ref".into()
    ));
}

#[test]
fn force_removes_the_output_of_a_run_whose_head_is_not_placed_but_nothing_else() {
    let fixture = fixture();
    let mut record = terminal(&fixture, 10);
    record.as_object_mut().unwrap().remove("final_head");
    let dir = run_with_homes(&fixture, "run-force", record);
    let forced = |force: bool| {
        crate::disk_hygiene::sweep_finished_runs_forced(
            &fixture.state,
            &fixture.pins,
            SystemTime::now(),
            Instant::now() + Duration::from_secs(60),
            true,
            |_| Ok(Default::default()),
            &[],
            |_| Ok(false),
            &|| true,
            force,
        )
        .unwrap()
        .0
    };
    let report = forced(false);
    assert!(all_present(&dir), "{report:?}");
    let report = forced(true);
    assert!(!dir.join(BUILD_OUTPUT[0]).exists(), "{report:?}");
    assert!(SANDBOX_HOMES.iter().all(|name| !dir.join(name).exists()));
    unlisted_kept(&dir);
}

#[test]
fn every_removal_names_its_run_and_the_pass_ends_with_a_total() {
    let fixture = fixture();
    run(&fixture, "run-named", terminal(&fixture, 10));
    let (report, _) = pass(&fixture, true);
    assert!(removals(&report)
        .iter()
        .all(|line| line.starts_with("removed run=run-named ") && line.contains(" bytes=")));
    let total = report.actions.last().unwrap();
    assert!(total.starts_with("run output total host="), "{total}");
    assert!(total.contains(" runs=1 bytes="), "{total}");
}
