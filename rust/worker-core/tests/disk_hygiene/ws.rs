use super::*;

/// An idle sibling gives back space and stays clean in both dry-run and apply modes.
#[test]
fn hand_writer_hygiene_leaves_idle_checkout_clean() {
    let (tmp, repo, roots) = fixture();
    let writers = tmp.path().join("writers");
    fs::create_dir(&writers).unwrap();
    let [busy, idle, young, tracked, leased] =
        ["busy", "idle", "young", "tracked", "leased"].map(|name| {
            let clone = writers.join(name);
            git(
                &repo,
                &[
                    "clone",
                    "-q",
                    repo.to_str().unwrap(),
                    clone.to_str().unwrap(),
                ],
            );
            let target = aged_rust_target(&clone, 8192);
            let tag = target.join("CACHEDIR.TAG");
            fs::write(&tag, "Signature: 8a477f597d28d172789f06886806bc55").unwrap();
            for path in [&tag, &target] {
                fs::File::open(path)
                    .unwrap()
                    .set_modified(SystemTime::now() - Duration::from_secs(3600))
                    .unwrap();
            }
            if name == "young" {
                fs::write(target.join("debug/output"), "fresh").unwrap();
            }
            if name == "tracked" {
                git(&clone, &["add", "-f", "rust/target/debug/output"]);
            }
            target
        });
    let _writer = pg_worker_core::cargo_cache::try_shared_lease(&leased)
        .unwrap()
        .unwrap();
    let cwd = busy.parent().unwrap().parent().unwrap();
    let references = serde_json::json!({
        "version": 1, "cwds": [cwd.as_os_str().as_encoded_bytes()],
        "open_paths": [], "cargo_targets": []
    });
    let reader = pg_worker_core::executable_test_support::write_script(
        tmp.path(),
        "references",
        &format!("#!/bin/sh\nprintf '%s\\n' '{references}'\n"),
    );
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let run = |mode| {
        Command::new(env!("CARGO_BIN_EXE_pg-disk-hygiene"))
            .args([
                mode,
                "--cleanup-free-bytes",
                &u64::MAX.to_string(),
                "--repo",
            ])
            .arg(&repo)
            .arg("--root")
            .arg(&roots)
            .arg("--pins")
            .arg(&pins)
            .arg("--tmp-root")
            .arg(tmp.path().join("scratch"))
            .arg("--state")
            .arg(tmp.path().join("state"))
            .env("HOME", tmp.path())
            .env_remove("XDG_CACHE_HOME")
            .env("PLANGRAPH_HAND_WRITER_ROOTS", &writers)
            .env_remove("PLANGRAPH_BUILD_MOUNTS")
            .env_remove("PLANGRAPH_WORKTREE_MOUNTS")
            .env("PLANGRAPH_CARGO_TARGET_DIR", tmp.path().join("shared"))
            .env("PG_PROCESS_INVENTORY", "reader")
            .env("PG_PROCESS_CWD_READER", &reader)
            .output()
            .unwrap()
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
    let dry: serde_json::Value = serde_json::from_slice(&dry_run.stdout).unwrap();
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
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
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
    let (tmp, repo, roots) = fixture();
    let scratch = tmp.path().join("scratch");
    fs::create_dir(&scratch).unwrap();
    let entries = [
        ("pg-route-policy-fixture", 7, true),
        ("memgraph-fixture", 7, false),
        ("run-old", 25, true),
        ("tmp.old", 25, false),
        ("pg-affected-legacy", 7, true),
        ("run-recent", 7, true),
        ("pg-recent", 1, true),
        ("unrelated", 30, true),
    ]
    .map(|(name, hours, directory)| {
        let path = scratch.join(name);
        let file = if directory {
            fs::create_dir(&path).unwrap();
            path.join("output")
        } else {
            path.clone()
        };
        fs::write(&file, [1u8; 8192]).unwrap();
        let old = SystemTime::now() - Duration::from_secs(hours * 3600);
        for entry in [&file, &path] {
            fs::File::open(entry).unwrap().set_modified(old).unwrap();
        }
        path
    });
    let reader = pg_worker_core::executable_test_support::write_script(
        tmp.path(),
        "references",
        "#!/bin/sh\noutput='{\"version\":1,\"cwds\":[],\"open_paths\":[],\"cargo_targets\":[]}'\nprintf '%s\\n' \"$output\"\n",
    );
    let output = run_pressure_cli(tmp.path(), &repo, &roots, &reader, "state", "--apply");
    assert_eq!(
        entries.map(|path| path.exists()),
        [false, false, false, false, false, true, true, true],
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(!scratch.join("tmp.old.plangraph-lock").exists());
}
