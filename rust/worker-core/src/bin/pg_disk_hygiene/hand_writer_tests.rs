//! Real-directory pressure, age and custody fixtures for the Linux hygiene pass.
use super::*;
use std::{fs, os::unix::fs::MetadataExt};

/// Create a standalone checkout with ignored build output and a local source edit.
fn built(root: &Path, name: &str, minutes: u64) -> (PathBuf, [PathBuf; 2]) {
    let clone = root.join(name);
    fs::create_dir_all(clone.join(".git")).unwrap();
    let git = |args: &[&str]| {
        let result = pg_worker_core::git_test_support::command(&clone)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{args:?}: {result:?}");
        result.stdout
    };
    git(&["init", "-q"]);
    fs::write(
        clone.join(".gitignore"),
        "rust/target/\nnode_modules/\n*.plangraph-lock\n",
    )
    .unwrap();
    fs::write(clone.join("source"), "committed").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "local work"]);
    fs::write(clone.join("source"), "in progress").unwrap();
    let target = clone.join("rust/target");
    let modules = clone.join("ui/node_modules");
    for output in [&target, &modules] {
        fs::create_dir_all(output).unwrap();
        fs::write(output.join("artifact"), [0; 512]).unwrap();
    }
    fs::write(
        target.join("CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
    for output in [&target, &modules] {
        pressure_tests::age_tree(
            output,
            SystemTime::now() - Duration::from_secs(minutes * 60),
        );
    }
    (clone, [target, modules])
}

/// Only the low device recovers old output. Age, process evidence and build locks keep siblings.
#[test]
fn hand_writer_pressure_cleans_only_the_low_device() {
    const PASS: &str = "PG_TEST_HAND_WRITER_PRESSURE_PASS";
    let Some(apply) = std::env::var_os(PASS) else {
        for enabled in ["0", "1"] {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "hand_writer_pressure_cleans_only_the_low_device",
                    "--nocapture",
                ])
                .env(PASS, enabled)
                .env_remove("PLANGRAPH_HAND_WRITER_APPLY");
            if enabled == "1" {
                command.env("PLANGRAPH_HAND_WRITER_APPLY", "1");
            }
            let output = command.output().unwrap();
            assert!(output.status.success(), "{output:?}");
        }
        return;
    };
    let first = tempfile::tempdir().unwrap();
    let in_checkout = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let id = |path: &Path| path.metadata().unwrap().dev();
    let fallback = if id(first.path()) == id(in_checkout.path()) {
        Some(tempfile::tempdir_in("/dev/shm").expect("a second writable test filesystem"))
    } else {
        None
    };
    let second = fallback.as_ref().unwrap_or(&in_checkout);
    assert_ne!(id(first.path()), id(second.path()));
    let writers = [first.path().join("writers"), second.path().join("writers")];
    let (_, healthy) = built(&writers[0], "healthy", 180);
    let (idle, outputs) = built(&writers[1], "idle", 30);
    let (process, busy) = built(&writers[1], "busy", 30);
    let (holder, open) = built(&writers[1], "open-file", 30);
    let (_, locked) = built(&writers[1], "locked", 30);
    let (_, young) = built(&writers[1], "young", 10);
    let _lease = pg_worker_core::cargo_cache::writer_lease(&locked[0]).unwrap();

    let pins = first.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let repo = first.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let init = pg_worker_core::git_test_support::command(&repo)
        .args(["init", "-q"])
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
    let args = [
        "--repo",
        repo.to_str().unwrap(),
        "--root",
        first.path().to_str().unwrap(),
        "--pins",
        pins.to_str().unwrap(),
        "--alarm-free-bytes",
        "1",
        "--cleanup-free-bytes",
        "21474836480",
        "--apply",
    ]
    .map(str::to_owned);
    let file = holder.join("source");
    let references = serde_json::json!({
        "version": 1, "cwds":[process.as_os_str().as_encoded_bytes()],
        "open_paths": [file.as_os_str().as_encoded_bytes()], "cargo_targets": [],
        "own_processes_complete": true
    });
    let run = |second_free, interrupt_after_rename| {
        execute_with(
            &args,
            crate::release::ReleasePolicy::Unrestricted,
            first.path(),
            first.path(),
            &first.path().join("units"),
            vec![],
            &writers,
            &Budget::new(Instant::now(), &Instant::now),
            Duration::ZERO,
            |_| {
                if interrupt_after_rename && outputs.iter().any(|path| !path.exists()) {
                    panic!("pass interrupted after rename");
                }
                HygieneInventory::decode(&serde_json::to_vec(&references).unwrap())
            },
            |path| {
                Ok(disk_runtime::DiskSpace {
                    free: if path.starts_with(second.path()) {
                        second_free
                    } else {
                        40 << 30
                    },
                    total: 100 << 30,
                })
            },
            || Ok((vec![], vec![], None)),
            Default::default(),
        )
        .unwrap()
    };

    let moderate = run(15 << 30, false);
    assert!(outputs.iter().all(|path| path.exists()), "{moderate:?}");
    if apply == "0" {
        let report = run(0, false);
        assert!(outputs.iter().all(|path| path.exists()), "{report:?}");
        assert!(
            report
                .kept
                .iter()
                .any(|row| row.reason == "hand_writer_report_only"),
            "{report:?}"
        );
        assert_eq!(report.devices[&id(second.path())].freed_bytes, 0);
        return;
    }
    let stopped = std::panic::catch_unwind(|| run(0, true));
    assert!(stopped.is_err());
    assert_eq!(outputs.iter().filter(|path| !path.exists()).count(), 1);
    let recovery = run(40 << 30, false);
    assert!(
        recovery.devices[&id(second.path())].freed_bytes > 0,
        "{recovery:?}"
    );
    assert_eq!(outputs.iter().filter(|path| path.exists()).count(), 1);
    let report = run(0, false);
    assert!(outputs.iter().all(|path| !path.exists()), "{report:?}");
    assert!(healthy.iter().all(|path| path.exists()), "{report:?}");
    assert_eq!(
        fs::read_to_string(idle.join("source")).unwrap(),
        "in progress"
    );
    let head = pg_worker_core::git_test_support::command(&idle)
        .args(["log", "-1", "--format=%s"])
        .output()
        .unwrap();
    assert_eq!(head.stdout, b"local work\n");
    let first_device = &report.devices[&id(first.path())];
    let second_device = &report.devices[&id(second.path())];
    assert_eq!(first_device.freed_bytes, 0, "{report:?}");
    assert_eq!(second_device.root, writers[1]);
    assert!(second_device.freed_bytes > 0, "{report:?}");
    for (paths, reason) in [
        (busy, "busy"),
        (open, "busy"),
        (locked, "leased"),
        (young, "young"),
    ] {
        for path in paths {
            assert!(path.exists());
            assert!(
                report
                    .kept
                    .iter()
                    .any(|row| row.path == path && row.reason == reason),
                "{path:?}: {report:?}"
            );
        }
    }
}
