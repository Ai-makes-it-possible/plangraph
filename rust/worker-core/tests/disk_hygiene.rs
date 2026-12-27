#![cfg(target_os = "linux")]
use pg_worker_core::disk_hygiene::{sweep, sweep_checked, Guards, Thresholds};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};
#[path = "support/disk_hygiene.rs"]
mod support;
use support::{aged_rust_target, fixture, git};

/// Isolate tests that call the cleanup library, which reads config from its own process.
macro_rules! isolated_fixture {
    () => {{
        if !support::isolated_test(|_| {}) {
            return;
        }
        fixture()
    }};
}

const CARGO_FIXTURE: &str = env!("CARGO_BIN_EXE_live_probe_child");

/// A real service-account proc scan publishes its preview with no fixture reader.
#[test]
fn real_proc_hygiene_publishes_a_preview_as_an_unprivileged_user() {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let (fixture, repo, roots) = fixture();
    let target = aged_rust_target(&roots.join("clean"), 8192);
    let mut command = pressure_cli(
        fixture.path(),
        &repo,
        &roots,
        Path::new("unused"),
        "state",
        "--dry-run",
    );
    command
        .env_remove("PG_PROCESS_CWD_READER")
        .env_remove("PG_PROCESS_INVENTORY");
    let witness = fixture.path().join("unreadable-process");
    fs::write(&witness, "").unwrap();
    let report = support::with_unreadable_proc(CARGO_FIXTURE, &witness, |pid| {
        let report = support::successful_report(&support::capture(&mut command));
        assert_eq!(report["unreadable_processes"][pid.to_string()], "cargo");
        report
    });
    assert_eq!(report["dry_run"], true);
    assert_eq!(report["error"], serde_json::Value::Null);
    assert!(!report["devices"].as_array().unwrap().is_empty());
    assert!(report["would_free_bytes"].as_u64().unwrap() > 0);
    assert!(target.is_dir());
    assert!(fixture
        .path()
        .join("state/disk-hygiene-delete-preview.json")
        .is_file());
}

/// The real CLI protects the busy checkout and private target and reclaims the idle sibling.
#[test]
fn active_build_in_a_keeps_only_a() {
    let (tmp, repo, root) = fixture();
    let cwd = root.join("clean");
    let [a, b] = ["clean", "dirty"].map(|name| aged_rust_target(&root.join(name), 8192));
    let deep = aged_rust_target(&tmp.path().join(".cache/session/nested"), 8192);
    let applied = support::with_live_cargo(CARGO_FIXTURE, &cwd, &a.join("debug/output"), |child| {
        let cwd = child.cwd().unwrap();
        let fd = child.open_file().unwrap();
        let inventory = serde_json::json!({"version": 1, "cwds": [cwd.as_os_str().as_encoded_bytes()],
            "open_paths": [fd.as_os_str().as_encoded_bytes()],
            "cargo_targets": [deep.as_os_str().as_encoded_bytes()]});
        let legacy = serde_json::json!([[cwd], true]);
        let reader = pg_worker_core::executable_test_support::write_script(tmp.path(), "reader", &format!(
            "#!/bin/sh\nif [ \"$1\" = --hygiene-references ]; then echo '{inventory}'; else echo '{legacy}'; fi\n"));
        run_pressure_cli(tmp.path(), &repo, &root, &reader, "state", "--apply")
    });
    assert!(applied.status.success(), "{applied:?}");
    assert!(a.is_dir());
    assert!(!b.exists(), "{}", String::from_utf8_lossy(&applied.stdout));
    let row = support::printed_report(&applied);
    for path in [&a, &deep] {
        assert!(path.is_dir());
        assert!(row["kept"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["path"] == path.to_str().unwrap() && row["reason"] == "busy"));
    }
}

/// Construct every cleanup CLI fixture through the same environment boundary.
fn hygiene_command(home: &Path) -> Command {
    support::hygiene_command(env!("CARGO_BIN_EXE_pg-disk-hygiene"), home)
}

/// Execute cleanup with an isolated checkout, scratch root and process reader.
fn run_pressure_cli(
    home: &Path,
    repo: &Path,
    root: &Path,
    reader: &Path,
    state: &str,
    mode: &str,
) -> std::process::Output {
    support::capture(&mut pressure_cli(home, repo, root, reader, state, mode))
}

/// Seed the previous preview for tests of an already released host.
fn release_fixture(command: &mut Command, state: &Path) {
    fs::create_dir_all(state).unwrap();
    fs::write(
        state.join("disk-hygiene-delete-preview.json"),
        r#"{"paths":[],"would_free_bytes":0}"#,
    )
    .unwrap();
    command.env("PG_DISK_HYGIENE_DELETE", "1");
}

/// Supply the CLI with only the paths and process evidence belonging to this case.
fn pressure_cli(
    home: &Path,
    repo: &Path,
    root: &Path,
    reader: &Path,
    state: &str,
    mode: &str,
) -> Command {
    let pins = home.join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let scratch = home.join("scratch");
    fs::create_dir_all(&scratch).unwrap();
    // The floor of a pass without a usable pressure ledger: half of the filesystem.
    let floor = u64::MAX.to_string();
    let mut command = hygiene_command(home);
    support::floor::hold_below_floor(&mut command, &home.join(state));
    command
        .args([mode, "--cleanup-free-bytes", &floor, "--repo"])
        .arg(repo)
        .arg("--root")
        .arg(root)
        .arg("--pins")
        .arg(pins)
        .arg("--tmp-root")
        .arg(scratch)
        .arg("--state")
        .arg(home.join(state))
        .env("PLANGRAPH_CARGO_TARGET_DIR", home.join("shared"))
        .env("PG_PROCESS_INVENTORY", "reader")
        .env("PG_PROCESS_CWD_READER", reader);
    if mode == "--apply" {
        release_fixture(&mut command, &home.join(state));
    }
    command
}

/// Invalid writer settings preserve known writer output and leave ordinary reclamation active.
#[test]
fn invalid_writer_settings_keep_writer_output_and_reclaim_other_caches() {
    let (tmp, repo, roots) = fixture();
    let home = tmp.path();
    let writers = home.join("writers");
    let writer = support::idle_writer_target(&repo, &writers.join("clone"));
    let ordinary = aged_rust_target(&roots.join("clean"), 8192);
    let settings = home.join(".config/plangraph");
    fs::create_dir_all(&settings).unwrap();
    fs::write(settings.join("hand-writer-reaper.env"), "invalid\n").unwrap();
    let inventory = serde_json::json!({
        "version": 1, "cwds": [home.as_os_str().as_encoded_bytes()],
        "open_paths": [], "cargo_targets": [], "own_processes_complete": true
    });
    let reader = pg_worker_core::executable_test_support::write_script(
        home,
        "reader",
        &format!("#!/bin/sh\nprintf '%s' '{inventory}'\n"),
    );
    let mut command = pressure_cli(home, &repo, &roots, &reader, "state", "--apply");
    command
        .env("PLANGRAPH_HAND_WRITER_ROOTS", &writers)
        .env("PLANGRAPH_HAND_WRITER_APPLY", "1");
    let output = support::capture(&mut command);
    let report = support::printed_report(&output);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(report["error"]
        .as_str()
        .unwrap()
        .contains("hand-writer settings unavailable"));
    assert!(writer.is_dir(), "{report:?}");
    assert!(!ordinary.exists(), "{report:?}");
    assert!(report["freed_bytes"].as_u64().unwrap() > 0, "{report:?}");
}

#[test]
fn stalled_pressure_exits_one_reports_and_enqueues() {
    use serde_json::{json, Value};
    let read = |path| serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap();
    let (tmp, repo, root) = fixture();
    let paths: Vec<_> = (1..=6)
        .map(|index| {
            let tree = root.join(format!("fixture-{index}"));
            git(
                &repo,
                &["worktree", "add", "--detach", tree.to_str().unwrap()],
            );
            aged_rust_target(&tree, index * 8192)
        })
        .collect();
    let refs: Vec<_> = paths
        .iter()
        .map(|path| path.as_os_str().as_encoded_bytes())
        .collect();
    let empty = json!({"version": 1, "cwds": [], "open_paths": [], "cargo_targets": []});
    let busy = json!({"version": 1, "cwds": [], "open_paths": refs, "cargo_targets": []});
    for (state, mode, old) in [
        ("apply", "--apply", false),
        ("dry", "--dry-run", false),
        ("old", "--apply", true),
    ] {
        let script = if old {
            "#!/bin/sh\necho '[[],false]'\n".to_owned()
        } else {
            format!(
                r#"#!/bin/sh
if [ -e "$0.seen" ]; then echo '{busy}'; else touch "$0.seen"; echo '{empty}'; fi
"#
            )
        };
        let reader = pg_worker_core::executable_test_support::write_script(
            tmp.path(),
            &format!("reader-{state}"),
            &script,
        );
        let output = run_pressure_cli(tmp.path(), &repo, &root, &reader, state, mode);
        assert_eq!(output.status.code(), Some(i32::from(mode == "--apply")));
        let report = support::printed_report(&output);
        let state = tmp.path().join(state);
        for filename in ["disk-hygiene.json", "disk-hygiene.ndjson"] {
            assert_eq!(read(state.join(filename)), report);
        }
        let reason = if old { "probe_unavailable" } else { "busy" };
        for path in &paths {
            assert!(path.is_dir() && report["kept"].as_array().unwrap().iter().any(|row|
                row["path"] == path.to_str().unwrap() && row["reason"] == reason));
        }
        let outbox = state.join("watchdog/outbox");
        let entries: Vec<_> = fs::read_dir(outbox).unwrap().map(Result::unwrap).collect();
        assert_eq!(entries.len(), 1);
        let event = read(entries[0].path());
        assert_eq!(event["rule"], "disk-hygiene-zero-progress");
        if old {
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("process reader incompatible"),
                "{:?}",
                output
            );
            assert_eq!(event["process_reader"], report["process_reader"]);
            assert!(
                !String::from_utf8_lossy(&output.stderr).contains("disk hygiene zero progress on ")
            );
        }
        if old {
            assert_eq!(report["error"], report["process_reader"]);
        } else if mode == "--dry-run" {
            assert!(report["error"].is_null());
        } else {
            assert_eq!(
                report["error"],
                format!(
                    "disk hygiene zero progress on {}",
                    event["mount"].as_str().unwrap()
                )
            );
        }
        let kept = event["kept"].as_array().unwrap();
        assert_eq!(kept.len(), 5);
        if !old {
            for (row, path) in kept.iter().zip(paths.iter().rev()) {
                assert_eq!(row["path"], path.to_str().unwrap());
                assert_eq!(row["reason"], "busy");
            }
        }
    }
}

/// Reclaim only worktrees left eligible by the fixture's recovery guards.
#[test]
fn disk_hygiene_pinned_dirty_and_live_survive_real_cleanup() {
    let (_tmp, repo, root) = isolated_fixture!();
    let guards = Guards {
        pinned: vec![root.join("pinned")],
        live: vec![root.join("live")],
    };
    let report = sweep(
        &repo,
        &root,
        &guards,
        SystemTime::now() + Duration::from_secs(90000),
        4_000_000_000,
        Thresholds::default(),
        true,
    )
    .unwrap();
    for name in ["pinned", "dirty", "live"] {
        assert!(root.join(name).join("target/cache").exists());
    }
    assert!(!root.join("clean/target").exists());
    assert!(report.alarm && report.freed_bytes >= 64);
    println!("cleanup freed_bytes={}", report.freed_bytes);
}

/// Honor process evidence that arrives immediately before removal.
#[test]
fn final_guard_can_keep_a_cache_in_an_idle_worktree() {
    let (_tmp, repo, root) = isolated_fixture!();
    let tree = root.join("clean");
    let now = SystemTime::now() + Duration::from_secs(24 * 3600 + 1);
    let guards = Guards {
        pinned: vec![root.join("pinned"), root.join("live")],
        live: vec![],
    };
    let run = |allow| {
        sweep_checked(
            &repo,
            &root,
            &guards,
            now,
            0,
            Thresholds::default(),
            true,
            |candidate| {
                assert_eq!(candidate, tree);
                Ok(allow)
            },
        )
        .unwrap()
    };
    let kept = run(false);
    assert_eq!(kept.freed_bytes, 0);
    assert!(kept
        .skipped
        .iter()
        .any(|line| line.contains("active work or build")));
    assert!(tree.join("target/cache").exists());
    assert_eq!(run(true).freed_bytes, 64);
    assert!(!tree.join("target").exists());
}
/// Keep ignored non-cache content and its containing worktree.
#[test]
fn disk_hygiene_ignored_non_cache_files_preserve_the_entire_tree() {
    let (_tmp, repo, root) = isolated_fixture!();
    fs::write(
        repo.join(".git/info/exclude"),
        ".env\nscratch/\ntarget-backup/\n",
    )
    .unwrap();
    let files = [
        "clean/.env",
        "pinned/scratch/notes private",
        "live/target-backup/cache",
    ];
    for file in files {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "valuable").unwrap();
    }
    for apply in [false, true] {
        let report = sweep(
            &repo,
            &root,
            &Guards::default(),
            SystemTime::now() + Duration::from_secs(90000),
            4_000_000_000,
            Thresholds::default(),
            apply,
        )
        .unwrap();
        assert!(report.actions.is_empty());
        assert_eq!(report.freed_bytes, 0);
        for file in files {
            assert_eq!(fs::read_to_string(root.join(file)).unwrap(), "valuable");
        }
        for tree in ["clean", "pinned", "live"] {
            assert!(root.join(tree).join("target/cache").exists());
            assert!(report
                .skipped
                .iter()
                .any(|reason| { reason.contains(tree) && reason.contains("ignored non-cache") }));
        }
    }
}
/// Continue sweeping when a registered checkout path disappears.
#[test]
fn disk_hygiene_vanished_worktree_is_reported_and_other_trees_are_cleaned() {
    let (_tmp, repo, root) = isolated_fixture!();
    // Leave Git's registration behind to model a tree disappearing after listing.
    fs::remove_dir_all(root.join("pinned")).unwrap();
    let report = sweep(
        &repo,
        &root,
        &Guards::default(),
        SystemTime::now() + Duration::from_secs(90000),
        4_000_000_000,
        Thresholds::default(),
        true,
    )
    .unwrap();
    assert!(report
        .skipped
        .iter()
        .any(|reason| { reason.contains("pinned") && reason.contains("filesystem unavailable") }));
    assert!(!root.join("clean/target").exists());
    assert!(root.join("dirty/untracked").exists());
}
/// Keep recent caches and leave dry-run projections on disk.
#[test]
fn disk_hygiene_dry_run_and_recent_worktrees_preserve_everything() {
    let (_tmp, repo, root) = isolated_fixture!();
    let report = sweep(
        &repo,
        &root,
        &Guards::default(),
        SystemTime::now() + Duration::from_secs(90000),
        4_000_000_000,
        Thresholds::default(),
        false,
    )
    .unwrap();
    assert!(!report.actions.is_empty() && report.freed_bytes == 0);
    assert!(root.join("clean/target/cache").exists());
    let recent = sweep(
        &repo,
        &root,
        &Guards::default(),
        SystemTime::now() + Duration::from_secs(23 * 3600),
        4_000_000_000,
        Thresholds::default(),
        true,
    )
    .unwrap();
    assert!(recent.actions.is_empty() && root.join("clean/target/cache").exists());
    let low = sweep(
        &repo,
        &root,
        &Guards::default(),
        SystemTime::now() + Duration::from_secs(90000),
        10_000_000_000,
        Thresholds::default(),
        true,
    )
    .unwrap();
    assert!(!low.alarm && low.actions.is_empty());
}

/// Reclaim ignored cache while keeping the unpublished branch and its worktree.
#[test]
fn disk_hygiene_unmerged_local_branch_keeps_worktree_but_reclaims_ignored_cache() {
    let (_tmp, repo, root) = isolated_fixture!();
    let clean = root.join("clean");
    fs::write(clean.join("valuable"), "unmerged").unwrap();
    git(&clean, &["add", "valuable"]);
    git(&clean, &["commit", "-qm", "local"]);
    let report = sweep(
        &repo,
        &root,
        &Guards::default(),
        SystemTime::now() + Duration::from_secs(90000),
        4_000_000_000,
        Thresholds::default(),
        true,
    )
    .unwrap();
    assert!(clean.join("valuable").exists() && !clean.join("target").exists());
    assert!(report.freed_bytes >= 64);
}

#[test]
fn disk_hygiene_missing_or_malformed_pin_and_live_state_abort() {
    let tmp = tempfile::tempdir().unwrap();
    let pins = tmp.path().join("pins.json");
    assert!(Guards::load(&pins, tmp.path()).is_err());
    fs::write(&pins, "[]").unwrap();
    fs::create_dir_all(tmp.path().join("runs/run-active")).unwrap();
    assert!(Guards::load(&pins, tmp.path())
        .unwrap()
        .protects(&tmp.path().join("runs/run-active")));
    fs::write(
        tmp.path().join("runs/run-active/record.json"),
        "{\"status\":\"running\",\"cwd\":17}",
    )
    .unwrap();
    assert!(Guards::load(&pins, tmp.path()).is_err());
}
/// Keep external data reachable through a symlinked cache.
#[test]
#[cfg(unix)]
fn disk_hygiene_symlinked_caches_never_touch_external_data() {
    let (_tmp, repo, root) = isolated_fixture!();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("keep"), "keep").unwrap();
    fs::remove_file(root.join("clean/target/cache")).unwrap();
    fs::remove_dir(root.join("clean/target")).unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("clean/target")).unwrap();
    let report = sweep(
        &repo,
        &root,
        &Guards::default(),
        SystemTime::now() + Duration::from_secs(90000),
        4_000_000_000,
        Thresholds::default(),
        true,
    )
    .unwrap();
    assert!(report
        .skipped
        .iter()
        .any(|s| s.contains("unsafe cache path")));
    assert!(outside.path().join("keep").exists());
    assert!(root.join("clean").exists());
}

/// Require a published reference before treating an unmerged checkout as disposable.
#[test]
fn disk_hygiene_missing_origin_ref_never_deletes_unmerged_branch() {
    let (_tmp, repo, root) = isolated_fixture!();
    let clean = root.join("clean");
    fs::write(clean.join("valuable"), "unmerged").unwrap();
    git(&clean, &["add", "valuable"]);
    git(&clean, &["commit", "-qm", "local"]);
    git(&repo, &["config", "branch.clean.remote", "origin"]);
    git(&repo, &["config", "branch.clean.merge", "refs/heads/clean"]);
    let report = sweep(
        &repo,
        &root,
        &Guards::default(),
        SystemTime::now() + Duration::from_secs(90000),
        4_000_000_000,
        Thresholds::default(),
        true,
    )
    .unwrap();
    assert!(clean.join("valuable").exists());
    assert_eq!(report.freed_bytes, 192);
}
/// Exclude tracked source from total cache bytes.
#[test]
fn disk_hygiene_cache_bytes_exclude_tracked_source() {
    let (_tmp, repo, root) = isolated_fixture!();
    let report = sweep(
        &repo,
        &root,
        &Guards::default(),
        SystemTime::now() + Duration::from_secs(90000),
        4_000_000_000,
        Thresholds::default(),
        true,
    )
    .unwrap();
    assert_eq!(report.freed_bytes, 192);
    assert!(root.join("clean/.gitignore").exists());
}
/// Keep the affected checkout when its Git probe fails.
#[test]
fn disk_hygiene_git_probe_failure_skips_one_tree() {
    let (_tmp, repo, root) = isolated_fixture!();
    fs::write(root.join("pinned/.git"), "invalid").unwrap();
    let result = sweep(
        &repo,
        &root,
        &Guards::default(),
        SystemTime::now() + Duration::from_secs(90000),
        4_000_000_000,
        Thresholds::default(),
        true,
    );
    assert!(result.is_ok());
    let report = result.unwrap();
    assert!(!root.join("clean/target").exists());
    assert!(report.skipped.iter().any(|s| s.contains("pinned")));
}
/// Replace an old healthy report even when the command names a missing checkout.
#[test]
fn disk_hygiene_cli_errors_replace_stale_report() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path();
    fs::write(state.join("disk-hygiene.json"), r#"{"alarm":false}"#).unwrap();
    let missing = state.join("missing");
    let output = support::capture(
        hygiene_command(state)
            .arg("--repo")
            .arg(&missing)
            .arg("--root")
            .arg(&missing)
            .arg("--pins")
            .arg(&missing)
            .arg("--tmp-root")
            .arg(state)
            .arg("--state")
            .arg(state),
    );
    assert!(!output.status.success());
    let row: serde_json::Value =
        serde_json::from_slice(&fs::read(state.join("disk-hygiene.json")).unwrap()).unwrap();
    assert_eq!(row["alarm"], true);
    assert!(row["error"].is_string());
}
/// Refuse contradictory modes before probing the environment.
#[test]
fn disk_hygiene_cli_refuses_conflicting_modes() {
    let tmp = tempfile::tempdir().unwrap();
    let output = support::capture(
        hygiene_command(tmp.path())
            .args(["--apply", "--dry-run", "--state"])
            .arg(tmp.path()),
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("conflicting"));
}

/// Persist an alarm when the fixture's run guards cannot be loaded.
#[test]
fn disk_hygiene_guard_failure_replaces_stale_healthy_report() {
    let tmp = tempfile::tempdir().unwrap();
    git(tmp.path(), &["init", "-q"]);
    fs::write(tmp.path().join("disk-hygiene.json"), r#"{"alarm":false}"#).unwrap();
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    fs::create_dir_all(tmp.path().join("runs/stray")).unwrap();
    fs::write(tmp.path().join("runs/stray/record.json"), "malformed").unwrap();
    let output = support::capture(
        hygiene_command(tmp.path())
            .arg("--repo")
            .arg(tmp.path())
            .arg("--root")
            .arg(tmp.path())
            .arg("--pins")
            .arg(pins)
            .arg("--state")
            .arg(tmp.path())
            .arg("--tmp-root")
            .arg(tmp.path()),
    );
    assert!(!output.status.success());
    let row: serde_json::Value =
        serde_json::from_slice(&fs::read(tmp.path().join("disk-hygiene.json")).unwrap()).unwrap();
    assert_eq!(row["alarm"], true);
    assert!(row["error"].as_str().unwrap().contains("expected value"));
}

/// Check large ignored caches without listing every file through Git.
#[test]
fn disk_hygiene_large_ignored_cache_does_not_overflow_git_probe() {
    let (_tmp, repo, root) = isolated_fixture!();
    for i in 0..16000 {
        fs::write(
            root.join("clean/target")
                .join(format!("{i:05}{}", "x".repeat(80))),
            "x",
        )
        .unwrap();
    }
    let report = sweep(
        &repo,
        &root,
        &Guards::default(),
        SystemTime::now() + Duration::from_secs(90000),
        4_000_000_000,
        Thresholds::default(),
        true,
    )
    .unwrap();
    assert!(!root.join("clean/target").exists(), "{:?}", report.skipped);
    assert_eq!(report.freed_bytes, 16192);
}

/// Discover ignored caches in both legacy and nested locations.
#[test]
fn legacy_and_nested_python_caches_are_reclaimed() {
    let (_tmp, repo, root) = isolated_fixture!();
    fs::write(
        repo.join(".git/info/exclude"),
        "__pycache__/\n.pytest_cache/\n",
    )
    .unwrap();
    let caches = [
        "rust/target",
        "src/pkg/__pycache__",
        ".pytest_cache",
        "tests/.pytest_cache",
    ];
    for cache in caches {
        let path = root.join("clean").join(cache);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("cache"), [0u8; 42]).unwrap();
    }
    for apply in [false, true] {
        let report = sweep(
            &repo,
            &root,
            &Guards::default(),
            SystemTime::now() + Duration::from_secs(90000),
            0,
            Thresholds::default(),
            apply,
        )
        .unwrap();
        assert!(
            report.skipped.iter().all(|s| !s.contains("clean")),
            "{:?}",
            report.skipped
        );
        for cache in caches {
            assert_eq!(root.join("clean").join(cache).exists(), !apply);
            assert!(report.actions.iter().any(|s| s.contains(cache)));
        }
    }
}

/// Compare the fixture's free-space sample with the configured alarm floor.
#[test]
fn alarm_uses_the_spawner_five_gib_floor() {
    let (_tmp, repo, root) = isolated_fixture!();
    let floor = 5 * 1024 * 1024 * 1024;
    assert_eq!(Thresholds::default().alarm_free_bytes, floor);
    for (free, alarm) in [(5_100_000_000, true), (floor - 1, true), (floor, false)] {
        let report = sweep(
            &repo,
            &root,
            &Guards::default(),
            SystemTime::now(),
            free,
            Thresholds::default(),
            false,
        )
        .unwrap();
        assert_eq!(report.alarm, alarm);
    }
}

/// Treat Git pathspec characters in a tracked cache name literally.
#[test]
fn tracked_python_cache_is_protected_even_with_pathspec_characters() {
    let (_tmp, repo, root) = isolated_fixture!();
    let tree = root.join("clean");
    let cache = tree.join("src/[pkg]/__pycache__");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("tracked"), "keep").unwrap();
    git(&tree, &["add", "--", "."]);
    git(&tree, &["commit", "-qm", "tracked fixture"]);
    let report = sweep(
        &repo,
        &root,
        &Guards::default(),
        SystemTime::now() + Duration::from_secs(90000),
        0,
        Thresholds::default(),
        true,
    )
    .unwrap();
    assert!(cache.join("tracked").exists());
    assert!(tree.join("target/cache").exists());
    assert!(report
        .skipped
        .iter()
        .any(|s| s.contains("clean") && s.contains("tracked cache")));
}

/// Keep a live checkout and a checkout with valuable files while retiring an idle one.
#[test]
fn old_fast_worktrees_are_swept_only_when_idle_and_disposable() {
    let (_tmp, repo, root) = isolated_fixture!();
    fs::write(repo.join(".git/info/exclude"), ".env\n").unwrap();
    for name in ["idle-fast", "live-fast", "private-fast"] {
        let tree = root.join(name);
        git(
            &repo,
            &[
                "worktree",
                "add",
                "--detach",
                tree.to_str().unwrap(),
                "HEAD",
            ],
        );
        fs::create_dir(tree.join("target")).unwrap();
        fs::write(tree.join("target/build"), [0; 128]).unwrap();
    }
    fs::write(root.join("private-fast/.env"), "valuable").unwrap();
    let live = root.join("live-fast");
    let report =
        support::with_live_cargo(CARGO_FIXTURE, &live, &live.join("target/build"), |child| {
            sweep_checked(
                &repo,
                &root,
                &Guards::default(),
                SystemTime::now() + Duration::from_secs(3 * 3600),
                u64::MAX,
                Thresholds::default(),
                true,
                |tree| Ok(!child.cwd()?.starts_with(tree)),
            )
            .unwrap()
        });
    assert!(!root.join("idle-fast").exists(), "{report:?}");
    assert!(live.join("target/build").is_file());
    assert!(root.join("private-fast/.env").is_file());
}

#[test]
fn outbox_failure_keeps_the_pressure_report() {
    use pg_worker_core::disk_hygiene::{Device, HygieneReport};
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path();
    fs::write(state.join("watchdog"), b"blocked").unwrap();
    let mut report = HygieneReport::new(Duration::ZERO, false);
    let device = Device::new(1, state.to_path_buf(), Some(7), Thresholds::default());
    report.devices.insert(1, device);
    report.sample_end(1, Ok(7), 1);
    let (saved, queued) = report.persist(state, || Ok("fixture-worker".into()));
    assert!(queued.is_err());
    let row: serde_json::Value = serde_json::from_slice(&saved.unwrap()).unwrap();
    assert_eq!(
        row["error"],
        format!("disk hygiene zero progress on {}", state.display())
    );
}

#[path = "disk_hygiene/protected_projects.rs"]
mod protected_projects;

#[path = "disk_hygiene/ws.rs"]
mod ws;
