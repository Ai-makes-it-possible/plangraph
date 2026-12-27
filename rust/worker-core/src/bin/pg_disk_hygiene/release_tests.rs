//! Run the filesystem pass with a controlled proc table and on-disk release state.
use super::*;
use std::{fs, os::unix::fs::symlink};

/// Make an owned scratch tree with either an old or fresh payload.
fn scratch(root: &Path, name: &str, bytes: usize, fresh: bool) -> PathBuf {
    let path = root.join(name);
    fs::create_dir(&path).unwrap();
    fs::write(path.join("affected_outcomes.py"), vec![0; bytes]).unwrap();
    let old = SystemTime::now() - Duration::from_secs(25 * 3600);
    fs::File::open(&path).unwrap().set_modified(old).unwrap();
    if !fresh {
        fs::File::open(path.join("affected_outcomes.py"))
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    path
}

/// Confirm that denied proc evidence does not block idle trees and that release needs both gates.
#[test]
fn release_preview_and_apply_use_observable_processes() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let repo = root.join("repo");
    let temp = root.join("tmp");
    let state = root.join("state");
    let proc = root.join("proc");
    let pins = root.join("pins.json");
    for dir in [&repo, &temp, &state, &proc] {
        fs::create_dir(dir).unwrap();
    }
    assert!(pg_worker_core::git_test_support::command(&repo)
        .args(["init", "--quiet"])
        .status()
        .unwrap()
        .success());
    let idle = scratch(&temp, "pgtest-idle", 8192, false);
    let cargo = temp.join("tmp-cargo-target");
    pg_worker_core::private_targets::seed_cargo_fixture(
        &cargo,
        SystemTime::now() - Duration::from_secs(25 * 3600),
        true,
    )
    .unwrap();
    let small = scratch(&temp, "tmp-test", 128, false);
    let affected = scratch(&temp, "pg-affected-stranded", 256, false);
    let basetemp = scratch(&temp, "pytest-12", 256, false);
    let fresh = scratch(&temp, ".tmp-fresh", 512, true);
    let mapped = scratch(&temp, "pgtest-mapped", 256, false);
    let cwd = scratch(&temp, "pgtest-cwd", 256, false);
    let exe = scratch(&temp, "pgtest-exe", 256, false);
    let fd = scratch(&temp, "pgtest-fd", 256, false);
    let pinned = scratch(&temp, "pgtest-pinned", 256, false);
    let live = scratch(&temp, "pgtest-live", 256, false);
    let main_component = temp.join("basic-analysis");
    fs::create_dir(&main_component).unwrap();
    let protected = scratch(&main_component, "pgtest-protected", 256, false);
    let unknown = temp.join("tmp-unknown");
    fs::create_dir(&unknown).unwrap();
    let stale = SystemTime::now() - Duration::from_secs(25 * 3600);
    let unsupported = temp.join(".tmp-project");
    fs::create_dir_all(unsupported.join(".git")).unwrap();
    fs::write(unsupported.join("affected_outcomes.py"), "").unwrap();
    let nested_repo = scratch(&temp, "tmp-with-checkout", 128, false);
    let checkout = nested_repo.join("checkout");
    fs::create_dir(&checkout).unwrap();
    pressure_tests::support::git(&checkout, &["init", "--quiet"]);
    fs::write(checkout.join("work.txt"), "unpublished work").unwrap();
    pressure_tests::support::git(&checkout, &["add", "work.txt"]);
    pressure_tests::support::git(&checkout, &["commit", "-qm", "local work"]);
    let nested_project = scratch(&temp, "tmp-with-protected-entry", 128, false);
    fs::write(nested_project.join("notes-basic-analysis"), "keep").unwrap();
    for path in [&unknown, &unsupported, &nested_repo, &nested_project] {
        pressure_tests::age_tree(path, stale);
    }
    let spawnd = temp.join(".tmp-spawnd");
    fs::create_dir(&spawnd).unwrap();
    fs::write(spawnd.join("pg-spawnd"), "fixture").unwrap();
    let pytest = temp.join("tmp-pytest");
    fs::create_dir_all(pytest.join("pytest-0")).unwrap();
    for path in [&spawnd, &pytest] {
        pressure_tests::age_tree(path, stale);
    }
    fs::write(&pins, serde_json::to_vec(&[&pinned]).unwrap()).unwrap();
    let live_run = state.join("recorded-live");
    fs::create_dir_all(&live_run).unwrap();
    fs::create_dir(state.join("runs")).unwrap();
    symlink(&live_run, state.join("runs/run-live")).unwrap();
    fs::write(
        live_run.join("record.json"),
        serde_json::to_vec(&serde_json::json!({"status":"running","cwd":live})).unwrap(),
    )
    .unwrap();

    for (pid, uid) in [(301, 42), (302, 43)] {
        let process = proc.join(pid.to_string());
        fs::create_dir(&process).unwrap();
        fs::write(
            process.join("stat"),
            format!("{pid} (fixture) S 1 {} 123", "0 ".repeat(17)),
        )
        .unwrap();
        fs::write(
            process.join("status"),
            format!("Uid:\t{uid}\t{uid}\t{uid}\t{uid}\n"),
        )
        .unwrap();
        // A directory in place of environ reliably fails even if the tests run as root.
        fs::create_dir(process.join("environ")).unwrap();
    }
    let process = proc.join("301");
    fs::create_dir(process.join("fd")).unwrap();
    symlink(&cwd, process.join("cwd")).unwrap();
    symlink(exe.join("affected_outcomes.py"), process.join("exe")).unwrap();
    symlink(fd.join("affected_outcomes.py"), process.join("fd/7")).unwrap();
    fs::write(
        process.join("maps"),
        format!(
            "1000-2000 r--p 00000000 00:01 1 {}\n",
            mapped.join("affected_outcomes.py").display()
        ),
    )
    .unwrap();
    let args = |flag| {
        [
            "--repo",
            repo.to_str().unwrap(),
            "--root",
            repo.to_str().unwrap(),
            "--pins",
            pins.to_str().unwrap(),
            flag,
        ]
        .map(str::to_owned)
    };
    let pass = |flag, enabled| {
        execute_with(
            &args(flag),
            linux_pass::ReleasePolicy::Host(enabled),
            &state,
            &root,
            &root.join("units"),
            vec![],
            &[],
            &Budget::new(Instant::now(), &Instant::now),
            Duration::ZERO,
            |deadline| disk_runtime::hygiene_cleanup_references_from(&proc, deadline),
            |_| {
                Ok(disk_runtime::DiskSpace {
                    free: 100 << 30,
                    total: 160 << 30,
                })
            },
            || Ok((vec![temp.clone(), main_component.clone()], vec![], None)),
            Default::default(),
        )
        .unwrap()
    };
    let delivery = state.join("runs/run-delivered");
    fs::create_dir(&delivery).unwrap();
    fs::write(delivery.join("attempt.delivered"), "").unwrap();
    let first = pass("--apply", true);
    assert_eq!(first.missing_run_records, 1);
    assert!(
        first.summary.dry_run && first.summary.error.is_none(),
        "{first:?}"
    );
    let preview = fs::read_to_string(state.join("disk-hygiene-delete-preview.json")).unwrap();
    let preview: serde_json::Value = serde_json::from_str(&preview).unwrap();
    let rows = preview["paths"].as_array().unwrap();
    assert_eq!(rows.len(), 7, "{preview:#}");
    assert!(rows
        .iter()
        .any(|row| row["path"] == cargo.to_str().unwrap()));
    assert!(!first
        .kept
        .iter()
        .any(|row| row.path == cargo && row.reason == "unrecognized"));
    let sizes: Vec<_> = rows
        .iter()
        .map(|row| row["bytes"].as_u64().unwrap())
        .collect();
    assert!(sizes.windows(2).all(|pair| pair[0] >= pair[1]));
    assert_eq!(preview["would_free_bytes"], sizes.iter().sum::<u64>());
    assert!(pass("--apply", false).summary.dry_run);
    assert!(pass("--dry-run", true).summary.dry_run);
    assert!(idle.exists());

    let applied = pass("--apply", true);
    assert!(
        !applied.summary.dry_run && applied.summary.error.is_none(),
        "{applied:?}"
    );
    for path in [idle, cargo, small, affected, basetemp, spawnd, pytest] {
        assert!(!path.exists(), "{} survived: {applied:?}", path.display());
    }
    for path in [
        fresh,
        mapped,
        cwd,
        exe,
        fd,
        pinned,
        live,
        protected,
        unknown,
        unsupported,
        nested_repo,
        nested_project,
    ] {
        assert!(path.exists(), "{} was removed: {applied:?}", path.display());
    }
    assert!(delivery.join("attempt.delivered").is_file());
    let record = applied.report_json().unwrap();
    assert_eq!(record["unreadable_process_count"], 2);
    assert_eq!(record["unreadable_processes"]["302"], "fixture");

    let preview = state.join("disk-hygiene-delete-preview.json");
    fs::remove_file(&preview).unwrap();
    fs::create_dir(preview).unwrap();
    let failed = pass("--apply", true);
    assert!(failed.summary.dry_run);
    assert!(failed.summary.error.as_deref().unwrap().contains("preview"));
    assert!(!failed.devices.is_empty());
    assert!(!failed.kept.is_empty());
}

/// An empty tmpfs contributes neither the lowest free reading nor its pressure alarm.
#[test]
fn release_preview_samples_tmpfs_only_when_it_has_cleanup_trees() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let mounted_fixture = tempfile::tempdir_in("/dev/shm").unwrap();
    let scratch_root = mounted_fixture.path().canonicalize().unwrap();
    let alias = root.join("shm-alias");
    symlink(&scratch_root, &alias).unwrap();
    let repo = root.join("repo");
    let proc = root.join("proc");
    let pins = root.join("pins.json");
    fs::create_dir(&repo).unwrap();
    fs::create_dir(&proc).unwrap();
    fs::write(&pins, "[]").unwrap();
    // The disk watermark reads the real disk, not the sample below. With the crossing of the
    // fixture's filesystem on record as reported, a nearly full computer raises no alarm here.
    let device = std::os::unix::fs::MetadataExt::dev(&fs::metadata(&root).unwrap());
    let reported = format!(r#"{{"{device}":{{"free":0,"total":1,"directories":[]}}}}"#);
    fs::write(root.join("disk-watermarks.json"), reported).unwrap();
    assert!(pg_worker_core::git_test_support::command(&repo)
        .args(["init", "--quiet"])
        .status()
        .unwrap()
        .success());
    let args = [
        "--repo",
        repo.to_str().unwrap(),
        "--root",
        repo.to_str().unwrap(),
        "--pins",
        pins.to_str().unwrap(),
        "--apply",
        "--shm-root",
        alias.to_str().unwrap(),
    ]
    .map(str::to_owned);
    let pass = || {
        let sample_root = scratch_root.clone();
        let mut report = execute_with(
            &args,
            linux_pass::ReleasePolicy::Host(false),
            &root,
            &root,
            &root.join("units"),
            vec![],
            &[],
            &Budget::new(Instant::now(), &Instant::now),
            Duration::ZERO,
            |deadline| disk_runtime::hygiene_cleanup_references_from(&proc, deadline),
            move |path| {
                Ok(disk_runtime::DiskSpace {
                    free: if path.starts_with(&sample_root) {
                        1
                    } else {
                        100 << 30
                    },
                    total: if path.starts_with(&sample_root) {
                        1 << 30
                    } else {
                        160 << 30
                    },
                })
            },
            || Ok((vec![scratch_root.clone()], vec![], None)),
            Default::default(),
        )
        .unwrap();
        let (receipt, alerts) = report.persist(&root, || Ok("fixture".into()));
        alerts.unwrap();
        serde_json::from_slice::<serde_json::Value>(&receipt.unwrap()).unwrap()
    };
    let empty = pass();
    assert_eq!(empty["alarm"], false);
    assert_eq!(empty["free_bytes"], 100u64 << 30);
    assert!(!root.join("watchdog/outbox").exists());
    let tree = scratch(&scratch_root, "pgtest-eligible", 512, false);
    let with_tree = pass();
    assert_eq!(with_tree["alarm"], true);
    assert_eq!(with_tree["free_bytes"], 1);
    assert_eq!(with_tree["free_bytes_mount"], "/dev/shm");
    assert_eq!(with_tree["error"], serde_json::Value::Null);
    let rows = with_tree["devices"].as_array().unwrap();
    let device = rows.iter().find(|row| row["mount"] == "/dev/shm").unwrap();
    assert_eq!(device["cleanup_floor_bytes"], (1u64 << 30) / 5 + 1);
    let event = fs::read_dir(root.join("watchdog/outbox"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let event: serde_json::Value =
        serde_json::from_slice(&fs::read(event.path()).unwrap()).unwrap();
    assert_eq!(event["rule"], "disk-hygiene-zero-progress");
    assert_eq!(event["mount"], "/dev/shm");
    assert!(with_tree["would_free_bytes"].as_u64().unwrap() >= 512);
    assert!(tree.is_dir());
}
