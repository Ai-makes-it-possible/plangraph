//! Real-directory pressure, age and custody fixtures for the Linux hygiene pass.
use super::*;
use std::{fs, os::unix::fs::MetadataExt};

/// Write the Cargo cache marker used by the target fixtures.
fn write_cache_tag(target: &Path) {
    fs::write(
        target.join("CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
}

/// Create a standalone checkout with ignored build output and a local source edit.
pub(super) fn built(root: &Path, name: &str, minutes: u64) -> (PathBuf, [PathBuf; 2]) {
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
        "/target/\nrust/target/\nnode_modules/\n*.plangraph-lock\n",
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
    write_cache_tag(&target);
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
    let managed = pg_worker_core::work_disks::worktree_root(first.path());
    let reviews = managed.join("fixture/review");
    let (review, _) = built(&reviews, "arbitrary-clone-name", 180);
    let count_only = [idle.join("target"), review.join("target")];
    for target in &count_only {
        fs::create_dir(target).unwrap();
        fs::write(target.join("artifact"), [0; 4096]).unwrap();
        write_cache_tag(target);
        pressure_tests::age_tree(target, SystemTime::now() - Duration::from_secs(10_800));
    }
    let unavailable = first.path().join("unlistable/review");
    fs::create_dir(unavailable.parent().unwrap()).unwrap();
    fs::write(&unavailable, "").unwrap();
    let (process, busy) = built(&writers[1], "busy", 30);
    let (holder, open) = built(&writers[1], "open-file", 30);
    let (_, locked) = built(&writers[1], "locked", 30);
    let (_, young) = built(&writers[1], "young", 10);
    let (excluded, protected) = built(&writers[1], "notes-basic-analysis-data", 180);
    let (_, inner) = built(&writers[1], "nested-protected", 180);
    fs::create_dir(inner[1].join("basic-analysis")).unwrap();
    let external = first.path().join("external");
    fs::create_dir(&external).unwrap();
    fs::write(external.join("artifact"), "outside").unwrap();
    let (_, links) = built(&writers[1], "symlink-output", 180);
    fs::remove_dir_all(&links[0]).unwrap();
    std::os::unix::fs::symlink(&external, &links[0]).unwrap();
    let bin = outputs[1].join(".bin");
    fs::create_dir(&bin).unwrap();
    for (name, destination) in [
        ("npm-tool", Path::new("../artifact")),
        ("external-tool", external.as_path()),
    ] {
        let link = bin.join(name);
        std::os::unix::fs::symlink(destination, &link).unwrap();
        let name = std::ffi::CString::new(link.as_os_str().as_encoded_bytes()).unwrap();
        let at = libc::timespec {
            tv_sec: 1,
            tv_nsec: 0,
        };
        // SAFETY: name is terminated and the times array has two initialized entries.
        let result = unsafe {
            libc::utimensat(
                libc::AT_FDCWD,
                name.as_ptr(),
                [at, at].as_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        assert_eq!(result, 0);
    }
    let old_time = SystemTime::now() - Duration::from_secs(30 * 60);
    for directory in [&bin, &outputs[1]] {
        fs::File::open(directory)
            .unwrap()
            .set_modified(old_time)
            .unwrap();
    }
    // A parked receipt claiming an output under an excluded name must keep it parked.
    let (parked_clone, old) = built(&writers[1], "parked-protected", 180);
    let protected_parent = parked_clone.join("ui/notes-basic-analysis-data");
    fs::create_dir(&protected_parent).unwrap();
    let state = parked_clone.join(".git/plangraph-output-reclaim");
    pg_worker_core::run::record_io::create_private_dir(&state).unwrap();
    let identity = old[1].metadata().unwrap();
    fs::rename(&old[1], state.join("output")).unwrap();
    fs::write(
        state.join("receipt.json"),
        serde_json::to_vec(&serde_json::json!({
            "original": "ui/notes-basic-analysis-data/node_modules",
            "identity": [identity.dev(), identity.ino()],
        }))
        .unwrap(),
    )
    .unwrap();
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
        "--root",
        managed.to_str().unwrap(),
        "--root",
        unavailable.to_str().unwrap(),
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
    let run = |second_free, interrupt_after_rename, start_in_clone, preview| {
        let mut args = args.clone();
        if preview {
            *args.last_mut().unwrap() = "--dry-run".into();
        }
        let sample_root = second.path().to_path_buf();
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
                let was_parked = outputs.iter().any(|path| !path.exists());
                if interrupt_after_rename && was_parked {
                    panic!("pass interrupted after rename");
                }
                if start_in_clone && was_parked {
                    let mut late = references.clone();
                    late["cwds"] = serde_json::json!([idle.as_os_str().as_encoded_bytes()]);
                    return HygieneInventory::decode(&serde_json::to_vec(&late).unwrap());
                }
                HygieneInventory::decode(&serde_json::to_vec(&references).unwrap())
            },
            move |path| {
                Ok(disk_runtime::DiskSpace {
                    free: if path.starts_with(&sample_root) {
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

    let moderate = run(15 << 30, false, false, false);
    assert!(outputs.iter().all(|path| path.exists()), "{moderate:?}");
    let json = moderate.report_json().unwrap();
    for target in [&healthy[0], &count_only[0], &count_only[1]] {
        assert!(
            json["counted_targets"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| {
                    row["path"] == target.to_str().unwrap()
                        && row["bytes"].as_u64().unwrap() >= 4096
                }),
            "{json}"
        );
    }
    assert!(moderate.summary.alarm);
    assert!(moderate
        .kept
        .iter()
        .any(|row| row.path == unavailable && row.reason == "root_unavailable"));
    if apply == "0" {
        let report = run(0, false, false, false);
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
    let late = run(0, false, true, false);
    assert!(
        outputs.iter().all(|path| path.join("artifact").is_file()),
        "{late:?}"
    );
    let stopped = std::panic::catch_unwind(|| run(0, true, false, false));
    assert!(stopped.is_err());
    assert_eq!(outputs.iter().filter(|path| !path.exists()).count(), 1);
    let preview = run(40 << 30, false, true, true);
    assert!(preview.summary.actions.is_empty(), "{preview:?}");
    assert_eq!(outputs.iter().filter(|path| !path.exists()).count(), 1);
    let recovery = run(40 << 30, false, false, false);
    assert!(
        recovery.devices[&id(second.path())].freed_bytes > 0,
        "{recovery:?}"
    );
    assert_eq!(outputs.iter().filter(|path| path.exists()).count(), 1);
    let report = run(0, false, false, false);
    assert!(outputs.iter().all(|path| !path.exists()), "{report:?}");
    assert!(
        count_only
            .iter()
            .all(|path| path.join("artifact").is_file()),
        "{report:?}"
    );
    assert!(healthy.iter().all(|path| path.exists()), "{report:?}");
    assert!(links[0].is_symlink());
    assert_eq!(
        fs::read_to_string(external.join("artifact")).unwrap(),
        "outside"
    );
    assert!(protected.iter().all(|path| path.exists()));
    assert!(report
        .kept
        .iter()
        .any(|row| row.path == excluded && row.reason == "protected_project"));
    assert!(inner[1].join("basic-analysis").is_dir());
    assert!(state.join("output/artifact").is_file());
    assert!(!protected_parent.join("node_modules").exists());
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
