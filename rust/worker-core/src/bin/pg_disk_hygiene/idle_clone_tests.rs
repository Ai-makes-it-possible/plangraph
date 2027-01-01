//! The build output of a clone a day idle goes at any free space; whatever is in use stays.
use super::hand_writer_tests::built;
use super::*;
use std::fs;

const DAY: u64 = 24 * 60;

/// One pass with `--apply` on a drive far above its cleanup floor.
fn pass(
    state: &Path,
    repo: &Path,
    writers: &[PathBuf],
    references: &serde_json::Value,
) -> HygieneReport {
    pass_with(state, repo, writers, references, |_| {
        Ok(disk_runtime::DiskSpace {
            free: 40 << 30,
            total: 100 << 30,
        })
    })
}

fn pass_with(
    state: &Path,
    repo: &Path,
    writers: &[PathBuf],
    references: &serde_json::Value,
    space: impl Fn(&Path) -> std::io::Result<disk_runtime::DiskSpace> + Send + Sync + 'static,
) -> HygieneReport {
    pass_in(state, repo, writers, vec![], references, space)
}

/// [`pass_with`] with scratch folders, where stray build output is looked for.
fn pass_in(
    state: &Path,
    repo: &Path,
    writers: &[PathBuf],
    scratch: Vec<PathBuf>,
    references: &serde_json::Value,
    space: impl Fn(&Path) -> std::io::Result<disk_runtime::DiskSpace> + Send + Sync + 'static,
) -> HygieneReport {
    let pins = state.join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let args = [
        "--repo",
        repo.to_str().unwrap(),
        "--root",
        state.to_str().unwrap(),
        "--pins",
        pins.to_str().unwrap(),
        "--alarm-free-bytes",
        "1",
        "--cleanup-free-bytes",
        "21474836480",
        "--apply",
    ]
    .map(str::to_owned);
    execute_with(
        &args,
        crate::release::ReleasePolicy::Unrestricted,
        state,
        state,
        &state.join("units"),
        vec![],
        writers,
        &Budget::new(Instant::now(), &Instant::now),
        Duration::ZERO,
        |_| HygieneInventory::decode(&serde_json::to_vec(references).unwrap()),
        space,
        move || Ok((scratch.clone(), vec![], None)),
        Default::default(),
    )
    .unwrap()
}

/// A stray build folder in scratch space goes after a day at any free space; a younger one stays.
#[test]
fn a_stray_target_in_scratch_goes_after_a_day_above_the_floor() {
    if !in_child("a_stray_target_in_scratch_goes_after_a_day_above_the_floor") {
        return;
    }
    let (_dir, state, repo) = scratch();
    let tmp = state.join("tmp");
    let stray = |name: &str, minutes: u64| {
        let target = tmp.join(name).join("target");
        fs::create_dir_all(target.join("debug")).unwrap();
        fs::write(target.join("debug/artifact"), [0; 512]).unwrap();
        fs::write(target.join(".rustc_info.json"), "{}").unwrap();
        super::pressure_tests::age_tree(
            &target,
            SystemTime::now() - Duration::from_secs(minutes * 60),
        );
        target
    };
    let old = stray("old-build", 2 * DAY);
    let young = stray("young-build", DAY - 60);
    let references = no_references(&state);
    let report = pass_in(&state, &repo, &[], vec![tmp], &references, |_| {
        Ok(disk_runtime::DiskSpace {
            free: 40 << 30,
            total: 100 << 30,
        })
    });
    assert!(!old.exists(), "{report:?}");
    assert!(young.exists(), "{report:?}");
    assert!(
        report
            .summary
            .actions
            .iter()
            .any(|row| row.starts_with("removed ") && row.contains("old-build/target")),
        "{report:?}"
    );
}

/// Leftover test folders of both generated forms go after a day; a younger one and one with an
/// open file stay.
#[test]
fn leftover_test_folders_go_after_a_day_and_a_young_or_open_one_stays() {
    if !in_child("leftover_test_folders_go_after_a_day_and_a_young_or_open_one_stays") {
        return;
    }
    let (_dir, state, repo) = scratch();
    let tmp = state.join("tmp");
    let leftover = |name: &str, minutes: u64| {
        let dir = tmp.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("output"), [0; 512]).unwrap();
        super::pressure_tests::age_tree(
            &dir,
            SystemTime::now() - Duration::from_secs(minutes * 60),
        );
        dir
    };
    let old_rust = leftover(".tmpOld0Ab", 2 * DAY);
    let old_python = leftover("tmpOld0Ab12", 2 * DAY);
    let young = leftover(".tmpYng0Ab", DAY - 60);
    let open = leftover(".tmpOpn0Ab", 2 * DAY);
    let references = serde_json::json!({
        "version": 1, "cwds": [state.join("elsewhere").as_os_str().as_encoded_bytes()],
        "open_paths": [open.join("output").as_os_str().as_encoded_bytes()],
        "cargo_targets": [], "own_processes_complete": true
    });
    let report = pass_in(&state, &repo, &[], vec![tmp], &references, |_| {
        Ok(disk_runtime::DiskSpace {
            free: 40 << 30,
            total: 100 << 30,
        })
    });
    assert!(!old_rust.exists() && !old_python.exists(), "{report:?}");
    assert!(young.exists() && open.exists(), "{report:?}");
}

#[test]
fn an_idle_clone_target_goes_above_the_floor_oldest_first_and_nothing_in_use_does() {
    const PASS: &str = "PG_TEST_IDLE_CLONE_PASS";
    if std::env::var_os(PASS).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "idle_clone_tests::an_idle_clone_target_goes_above_the_floor_oldest_first_and_nothing_in_use_does",
                "--nocapture",
            ])
            .env(PASS, "1")
            .env("PLANGRAPH_HAND_WRITER_APPLY", "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().canonicalize().unwrap();
    let repo = state.join("repo");
    fs::create_dir(&repo).unwrap();
    let init = pg_worker_core::git_test_support::command(&repo)
        .args(["init", "-q"])
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
    let writers = state.join("writers");
    let health = state.join("Health");
    let analysis = state.join("basic-analysis");
    let (newest, [new_target, new_modules]) = built(&writers, "newest-idle", 2 * DAY);
    let (_, [mid_target, _]) = built(&writers, "middle-idle", DAY + 60);
    let (_, [young_target, _]) = built(&writers, "young", DAY - 60);
    let (busy, [busy_target, _]) = built(&writers, "cwd", 3 * DAY);
    let (open, [open_target, _]) = built(&writers, "open-file", 3 * DAY);
    let (_, [locked_target, _]) = built(&writers, "locked", 3 * DAY);
    let (_, [health_target, _]) = built(&health, "clone", 3 * DAY);
    let (_, [analysis_target, _]) = built(&analysis, "clone", 3 * DAY);
    std::os::unix::fs::symlink(&newest, writers.join("link-to-newest")).unwrap();
    let _lease = pg_worker_core::cargo_cache::writer_lease(&locked_target).unwrap();
    let references = serde_json::json!({
        "version": 1, "cwds": [busy.as_os_str().as_encoded_bytes()],
        "open_paths": [open.join("source").as_os_str().as_encoded_bytes()],
        "cargo_targets": [], "own_processes_complete": true
    });
    let roots = [writers.clone(), health.clone(), analysis.clone()];
    let report = pass(&state, &repo, &roots, &references);
    for gone in [&new_target, &mid_target] {
        assert!(!gone.exists(), "{report:?}");
    }
    for kept in [
        &young_target,
        &busy_target,
        &open_target,
        &locked_target,
        &health_target,
        &analysis_target,
        &new_modules,
    ] {
        assert!(kept.exists(), "{kept:?}: {report:?}");
    }
    // The clone, its sources and commits stay, and the link to it is no second clone.
    assert_eq!(
        fs::read_to_string(newest.join("source")).unwrap(),
        "in progress"
    );
    assert!(newest.join(".git").is_dir());
    assert!(writers.join("link-to-newest").is_symlink());
    let removed: Vec<_> = report
        .summary
        .actions
        .iter()
        .filter(|row| row.starts_with("removed ") && row.contains("/rust/target"))
        .collect();
    assert_eq!(removed.len(), 2, "{report:?}");
    assert!(removed[0].contains("newest-idle") && removed[1].contains("middle-idle"));
    assert!(
        removed.iter().all(|row| row.contains(" bytes=")),
        "{removed:?}"
    );
}

/// Run `name` again in a child process that may remove hand-writer output.
fn in_child(name: &str) -> bool {
    const PASS: &str = "PG_TEST_IDLE_CLONE_PASS";
    if std::env::var_os(PASS).is_some() {
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("idle_clone_tests::{name}"), "--nocapture"])
        .env(PASS, "1")
        .env("PLANGRAPH_HAND_WRITER_APPLY", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    false
}

fn scratch() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().canonicalize().unwrap();
    let repo = state.join("repo");
    fs::create_dir(&repo).unwrap();
    let init = pg_worker_core::git_test_support::command(&repo)
        .args(["init", "-q"])
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
    (dir, state, repo)
}

/// A complete inventory whose one process works elsewhere.
fn no_references(state: &Path) -> serde_json::Value {
    serde_json::json!({
        "version": 1, "cwds": [state.join("elsewhere").as_os_str().as_encoded_bytes()],
        "open_paths": [], "cargo_targets": [], "own_processes_complete": true
    })
}

/// Clones go oldest first by the newest file in their build output, not by the folder's own date.
#[test]
fn clone_targets_go_in_the_order_of_their_newest_file() {
    if !in_child("clone_targets_go_in_the_order_of_their_newest_file") {
        return;
    }
    let (_dir, state, repo) = scratch();
    let writers = state.join("writers");
    let (_, [a_target, _]) = built(&writers, "a-clone", 3 * DAY);
    let (_, [b_target, _]) = built(&writers, "b-clone", 2 * DAY);
    // The folder of a is the older one, but its newest file is younger than that of b.
    let at = std::time::SystemTime::now() - Duration::from_secs(36 * 3600);
    fs::File::open(a_target.join("artifact"))
        .unwrap()
        .set_modified(at)
        .unwrap();
    let references = no_references(&state);
    let report = pass(&state, &repo, &[writers], &references);
    assert!(!a_target.exists() && !b_target.exists(), "{report:?}");
    let removed: Vec<_> = report
        .summary
        .actions
        .iter()
        .filter(|row| row.starts_with("removed ") && row.contains("/rust/target"))
        .collect();
    assert!(removed[0].contains("b-clone"), "{removed:?}");
}

/// Once removals bring the drive to its floor, output younger than a day stays.
#[test]
fn output_under_a_day_old_stays_once_the_floor_is_met() {
    if !in_child("output_under_a_day_old_stays_once_the_floor_is_met") {
        return;
    }
    let (_dir, state, repo) = scratch();
    let writers = state.join("writers");
    let (_, [old_target, _]) = built(&writers, "old", 2 * DAY);
    let (_, [recent_target, _]) = built(&writers, "recent", 180);
    let references = no_references(&state);
    let probe = old_target.clone();
    // Below the 20 GiB floor until the old output is gone, then above it.
    let report = pass_with(&state, &repo, &[writers], &references, move |_| {
        let free = if probe.exists() { 18 << 30 } else { 40 << 30 };
        Ok(disk_runtime::DiskSpace {
            free,
            total: 100 << 30,
        })
    });
    assert!(!old_target.exists(), "{report:?}");
    assert!(recent_target.exists(), "{report:?}");
}
