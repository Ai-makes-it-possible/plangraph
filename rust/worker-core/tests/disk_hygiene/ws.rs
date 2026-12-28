use super::*;
use support::{idle_writer_target, successful_report};
/// Reclaim an idle slot under an isolated shared-cache cap.
#[test]
fn disk_hygiene_cli_trims_over_cap_idle_pool_slots_beside_the_shared_target() {
    let (tmp, repo, root) = fixture();
    let primary = tmp.path().join("cache/cargo-target");
    let slot = tmp.path().join("cache/cargo-target-pool/slot-1");
    fs::create_dir_all(slot.join("debug")).unwrap();
    fs::write(slot.join("debug/blob"), vec![0u8; 16384]).unwrap();
    fs::write(slot.join(".rustc_info.json"), r#"{"rustc_fingerprint":0}"#).unwrap();
    fs::write(slot.join("debug/.cargo-lock"), "").unwrap();
    let old = SystemTime::now() - Duration::from_secs(25 * 3600);
    for entry in ["debug/blob", "debug/.cargo-lock", "debug"] {
        fs::File::open(slot.join(entry))
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    fs::create_dir_all(&primary).unwrap();
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    fs::create_dir_all(tmp.path().join("home")).unwrap();
    fs::create_dir_all(tmp.path().join("tmp-sweep")).unwrap();
    let reader = tmp.path().join("process-cwds");
    pg_worker_core::executable_test_support::write_executable(
        &reader,
        "#!/bin/sh\necho '{\"version\":1,\"cwds\":[],\"open_paths\":[],\"cargo_targets\":[]}'\n",
    );
    let mut command = hygiene_command(&tmp.path().join("home"));
    release_fixture(&mut command, &state);
    let output = support::capture(
        command
            .args(["--apply", "--shared-target-cap-bytes", "2048", "--repo"])
            .arg(&repo)
            .arg("--root")
            .arg(&root)
            .arg("--pins")
            .arg(&pins)
            .arg("--tmp-root")
            .arg(tmp.path().join("tmp-sweep"))
            .arg("--state")
            .arg(&state)
            .env("PG_PROCESS_CWD_READER", &reader)
            .env("PG_PROCESS_INVENTORY", "reader")
            .env("PLANGRAPH_CARGO_TARGET_DIR", &primary),
    );
    let row: serde_json::Value =
        serde_json::from_slice(&fs::read(state.join("disk-hygiene.json")).unwrap()).unwrap();
    assert!(output.status.success(), "{row}");
    assert!(
        !slot.join("debug/blob").exists(),
        "idle over-cap slot must be trimmed: {row}"
    );
    assert!(row["actions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a.as_str().is_some_and(|a| a.contains("pool_"))));
}

/// Even a fixture configured to apply must clear inherited site roots.
#[test]
fn hygiene_fixtures_clear_site_roots() {
    const SITE: &str = "PG_TEST_HYGIENE_SITE";
    const TEST: &str = "ws::hygiene_fixtures_clear_site_roots";
    let settings = [
        ("PLANGRAPH_HAND_WRITER_ROOTS", "writers"),
        ("PLANGRAPH_BUILD_MOUNTS", "offline-build"),
        ("PLANGRAPH_WORKTREE_MOUNTS", "offline-worktree"),
        ("PLANGRAPH_CARGO_TARGET_DIR", "shared"),
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_CONFIG_HOME", "config"),
        ("PG_DISK_FLOOR_GIB", "invalid"),
        ("PG_DISK_HOLD_GIB", "invalid"),
        ("PG_DISK_RESUME_GIB", "invalid"),
        ("PLANGRAPH_WORK_COPY_DSN", "dbname=fixture invalid-key=1"),
    ];
    let Some(site) = std::env::var_os(SITE).map(PathBuf::from) else {
        let (tmp, repo, _) = fixture();
        let site = tmp.path().join("site");
        let writers = site.join("writers");
        fs::create_dir_all(&writers).unwrap();
        let untouched = idle_writer_target(&repo, &writers.join("fixture"));
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", TEST, "--nocapture"])
            .env(SITE, &site)
            .env("XDG_RUNTIME_DIR", site.join("runtime"))
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={}", site.join("runtime/bus").display()),
            )
            .env("HOST_LINK_ID", "fixture-parent");
        for (name, value) in settings {
            child.env(name, site.join(value));
        }
        let output =
            pg_worker_core::host_command::capture(&mut child, Duration::from_secs(90)).unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(untouched.is_dir());
        return;
    };

    let (tmp, repo, roots) = fixture();
    let target = aged_rust_target(&roots.join("clean"), 8192);
    let reader = pg_worker_core::executable_test_support::write_script(
        tmp.path(),
        "references",
        "#!/bin/sh\necho '{\"version\":1,\"cwds\":[],\"open_paths\":[],\"cargo_targets\":[]}'\n",
    );
    let output = run_pressure_cli(tmp.path(), &repo, &roots, &reader, "state", "--apply");
    let row = successful_report(&output);
    assert!(!target.exists(), "{row:#}");
    assert!(!row.to_string().contains(site.to_str().unwrap()), "{row:#}");
    assert!(!row.to_string().contains("work-copy"), "{row:#}");

    let command = hygiene_command(tmp.path());
    let fixture_env: std::collections::BTreeMap<_, _> = command.get_envs().collect();
    for (key, expected) in [
        (
            "XDG_RUNTIME_DIR",
            tmp.path().join("runtime").into_os_string(),
        ),
        (
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}", tmp.path().join("runtime/bus").display()).into(),
        ),
        ("HOST_LINK_ID", "fixture".into()),
    ] {
        assert_eq!(
            fixture_env[std::ffi::OsStr::new(key)],
            Some(expected.as_os_str())
        );
    }
    for (key, value) in settings {
        assert_eq!(
            std::env::var_os(key).map(PathBuf::from),
            Some(site.join(value))
        );
        assert!(
            command
                .get_envs()
                .any(|(name, value)| name == key && value.is_none()),
            "{key}"
        );
    }
}

/// An optional pressure ledger must never disable the disk cleanup pass. Without its floors the
/// stated one stands, and that counts up to half of the filesystem only; the removal shown is
/// therefore the idle main target's, which goes however much space is free.
#[test]
fn unusable_pressure_floors_do_not_disable_hygiene() {
    use pg_worker_core::{
        disk_pressure::{self, Limits},
        disk_runtime::disk_space,
    };
    use std::{collections::BTreeMap, os::unix::fs::MetadataExt};

    let (tmp, repo, roots) = fixture();
    let state = tmp.path().join("state");
    fs::create_dir(&state).unwrap();
    let stated_floor = disk_space(tmp.path()).unwrap().total / 2;
    let reader = pg_worker_core::executable_test_support::write_script(
        tmp.path(),
        "references",
        "#!/bin/sh\necho '{\"version\":1,\"cwds\":[],\"open_paths\":[],\"cargo_targets\":[]}'\n",
    );
    let ledger = state.join("disk-build-pressure.json");
    for condition in ["bad config", "corrupt ledger", "unreadable ledger"] {
        let target = aged_rust_target(&repo, 8192);
        let mut command = pressure_cli(tmp.path(), &repo, &roots, &reader, "state", "--apply");
        match condition {
            "bad config" => {
                let device = roots.metadata().unwrap().dev();
                disk_pressure::record(
                    &state,
                    1,
                    BTreeMap::from([(device, 1)]),
                    Limits::new(1, 2, 3).unwrap(),
                )
                .unwrap();
                command.env("PG_DISK_RESUME_GIB", "invalid");
            }
            "corrupt ledger" => fs::write(&ledger, "{").unwrap(),
            _ => {
                fs::remove_file(&ledger).unwrap();
                fs::create_dir(&ledger).unwrap();
            }
        }
        let output = support::capture(&mut command);
        let row = successful_report(&output);
        assert!(!target.exists(), "{condition}: {row:#}");
        assert_eq!(
            row["devices"][0]["cleanup_floor_bytes"], stated_floor,
            "{condition}: {row:#}"
        );
        assert!(
            row["skipped"].as_array().unwrap().iter().any(|entry| {
                entry
                    .as_str()
                    .unwrap()
                    .contains("disk pressure floors unavailable")
            }),
            "{condition}: {row:#}"
        );
        assert!(
            row["kept"].as_array().unwrap().iter().any(|entry| {
                entry["path"] == ledger.to_str().unwrap()
                    && entry["reason"] == "pressure_floors_unavailable"
            }),
            "{condition}: {row:#}"
        );
    }
}

/// An idle sibling gives back space and stays clean in both dry-run and apply modes.
#[test]
fn hand_writer_hygiene_leaves_idle_checkout_clean() {
    let (tmp, repo, roots) = fixture();
    let writers = tmp.path().join("writers");
    fs::create_dir(&writers).unwrap();
    let [busy, idle, young, tracked, leased] =
        ["busy", "idle", "young", "tracked", "leased"].map(|name| {
            let clone = writers.join(name);
            let target = idle_writer_target(&repo, &clone);
            git(
                &clone,
                &[
                    "remote",
                    "set-url",
                    "origin",
                    "https://example.invalid/fixture/repo.git",
                ],
            );
            if name == "young" {
                fs::write(target.join("debug/output"), "fresh").unwrap();
                fs::File::open(&target)
                    .unwrap()
                    .set_modified(SystemTime::now())
                    .unwrap();
            }
            if name == "tracked" {
                git(&clone, &["add", "-f", "rust/target/debug/output"]);
            }
            target
        });
    let _writer = pg_worker_core::cargo_cache::try_shared_lease(&leased)
        .unwrap()
        .unwrap();
    let cwd = &busy;
    let references = serde_json::json!({
        "version": 1, "cwds": [cwd.as_os_str().as_encoded_bytes()],
        "open_paths": [], "cargo_targets": [], "own_processes_complete": true
    });
    let reader = pg_worker_core::executable_test_support::write_script(
        tmp.path(),
        "references",
        &format!("#!/bin/sh\nprintf '%s\\n' '{references}'\n"),
    );
    let run = |mode| {
        support::capture(
            pressure_cli(tmp.path(), &repo, &roots, &reader, "state", mode)
                .env("PLANGRAPH_HAND_WRITER_ROOTS", &writers)
                .env("PLANGRAPH_HAND_WRITER_APPLY", "1"),
        )
    };
    let checkout = idle.parent().unwrap().parent().unwrap();
    let clean = || {
        let status = pg_worker_core::disk_hygiene::git(
            checkout,
            &["status", "--porcelain", "--untracked-files=all"],
        )
        .unwrap();
        assert!(status.is_empty(), "{status}");
    };
    let dry_run = run("--dry-run");
    let dry = successful_report(&dry_run);
    assert!(
        dry["actions"].as_array().unwrap().iter().any(|row| {
            row.as_str().is_some_and(|action| {
                action.starts_with("would-remove") && action.contains(idle.to_str().unwrap())
            })
        }),
        "{dry:#}"
    );
    assert!(idle.is_dir());
    clean();
    let output = run("--apply");
    let report = successful_report(&output);
    assert!(!idle.exists(), "{report:#}");
    assert!(checkout.join(".git").is_dir());
    clean();
    assert!(report["freed_bytes"].as_u64().unwrap() > 0, "{report:#}");
    assert!(
        report["devices"].as_array().unwrap().iter().any(|row| {
            row["root"] == writers.to_str().unwrap()
                && row["freed_bytes"].as_u64().is_some_and(|bytes| bytes > 0)
        }),
        "{report:#}"
    );
    for (path, reason) in [
        (&busy, "busy"),
        (&young, "young"),
        (&tracked, "unsafe"),
        (&leased, "leased"),
    ] {
        assert!(path.is_dir());
        assert!(
            report["kept"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| { row["path"] == path.to_str().unwrap() && row["reason"] == reason }),
            "{report:#}"
        );
    }
}

/// Incident scratch obeys its absolute age even on a device below the cleanup floor.
#[test]
fn tmp_scratch_uses_family_age_and_keeps_unknown_entries() {
    use pg_worker_core::run::record_io::create_private_dir;
    use std::os::fd::AsRawFd;

    let (tmp, repo, roots) = fixture();
    let scratch = tmp.path().join("scratch");
    fs::create_dir(&scratch).unwrap();
    let leased = scratch.join("pg-affected-leased");
    create_private_dir(&leased).unwrap();
    let lease_path = leased.join(".lease");
    fs::write(&lease_path, "plangraph-affected-pytest-v1\n").unwrap();
    let lease = fs::File::open(&lease_path).unwrap();
    // SAFETY: the file keeps a valid descriptor open throughout the fixture.
    assert_eq!(
        unsafe { libc::flock(lease.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let old = SystemTime::now() - Duration::from_secs(25 * 3600);
    lease.set_modified(old).unwrap();
    fs::File::open(&leased).unwrap().set_modified(old).unwrap();

    let entries = [
        ("pg-route-policy-fixture", 24 * 60 + 2, true, false),
        ("memgraph-fixture", 24 * 60 + 2, false, false),
        ("native-writer-e2e-fixture", 24 * 60 + 2, true, false),
        ("alphafix-fixture", 24 * 60 + 2, true, false),
        ("run-old", 24 * 60 + 2, true, false),
        ("tmp.old", 24 * 60 + 2, false, false),
        ("pg-affected-legacy", 25 * 60, true, true),
        ("run-recent", 24 * 60 - 2, true, true),
        ("pg-recent", 24 * 60 - 2, true, true),
        ("unrelated", 30 * 60, true, true),
    ]
    .map(|(name, minutes, directory, remains)| {
        let path = scratch.join(name);
        let file = if directory {
            create_private_dir(&path).unwrap();
            path.join("output")
        } else {
            path.clone()
        };
        fs::write(&file, [1u8; 8192]).unwrap();
        let old = SystemTime::now() - Duration::from_secs(minutes * 60);
        for entry in [&file, &path] {
            fs::File::open(entry).unwrap().set_modified(old).unwrap();
        }
        (path, remains)
    });
    let unleased = scratch.join("pg-affected-legacy");
    let nested = unleased.join("target");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join(".rustc_info.json"), "{}").unwrap();
    for path in [
        nested.join(".rustc_info.json"),
        nested.clone(),
        unleased.clone(),
    ] {
        fs::File::open(path).unwrap().set_modified(old).unwrap();
    }
    let reader = pg_worker_core::executable_test_support::write_script(
        tmp.path(),
        "references",
        "#!/bin/sh\noutput='{\"version\":1,\"cwds\":[],\"open_paths\":[],\"cargo_targets\":[]}'\nprintf '%s\\n' \"$output\"\n",
    );
    let output = run_pressure_cli(tmp.path(), &repo, &roots, &reader, "state", "--apply");
    let row = successful_report(&output);
    for (path, remains) in entries {
        assert_eq!(path.exists(), remains, "{}: {row:#}", path.display());
    }
    assert!(leased.is_dir());
    assert!(nested.is_dir(), "{row:#}");
    for (path, reason) in [
        (leased, "leased"),
        (scratch.join("pg-affected-legacy"), "unrecognized"),
    ] {
        assert!(
            row["kept"].as_array().unwrap().iter().any(|entry| {
                entry["path"] == path.to_str().unwrap() && entry["reason"] == reason
            }),
            "{row:#}"
        );
    }
    assert!(!scratch.join("tmp.old.plangraph-lock").exists());
}
