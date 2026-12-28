//! On-disk run ownership and Cargo pool fixtures for host-sync reclamation.
use super::*;
use crate::{disk_hygiene::Guards, git_test_support, shared_target::CACHEDIR_SIGNATURE};
use std::time::Instant;

/// Run isolated fixture Git commands without importing the host configuration.
fn git(repo: &Path, args: &[&str]) {
    let output = git_test_support::command(repo).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?}: {:?}", output.stderr);
}

/// Make a tagged, ignored build target in a real linked checkout.
fn cache(checkout: &Path) -> PathBuf {
    let target = checkout.join("target");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("CACHEDIR.TAG"), CACHEDIR_SIGNATURE).unwrap();
    fs::write(target.join("artifact"), [0; 512]).unwrap();
    target
}

/// Pressure cleanup uses terminal ownership and keeps live, unowned, and protected output.
#[test]
fn finished_run_targets_reap_only_verified_inactive_caches() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    let seed = temp.path().join("seed");
    fs::create_dir(&state).unwrap();
    fs::create_dir(&seed).unwrap();
    git(&seed, &["init", "-b", "main"]);
    fs::write(seed.join(".gitignore"), "target/\n").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-m", "base"]);
    let runs = state.join("runs");
    fs::create_dir(&runs).unwrap();
    let primary = temp.path().join("build-target");
    let mut expected = Vec::new();
    for (id, status, reason) in [
        ("run-00000001", "completed", None),
        ("run-00000002", "running", Some(" (live run)")),
        ("run-00000003", "completed", Some(": protected project")),
    ] {
        let run = runs.join(id);
        fs::create_dir(&run).unwrap();
        let tree = run.join("worktree");
        git(
            &seed,
            &["worktree", "add", "--detach", tree.to_str().unwrap()],
        );
        let target = if id.ends_with('3') {
            let target = tree.join("rust/target");
            fs::create_dir_all(&target).unwrap();
            fs::write(target.join("CACHEDIR.TAG"), CACHEDIR_SIGNATURE).unwrap();
            fs::write(target.join("notes-basic-analysis"), "retain").unwrap();
            target
        } else {
            cache(&tree)
        };
        fs::write(
            run.join("record.json"),
            serde_json::to_vec(&serde_json::json!({
                "status": status, "cwd": tree, "repo": seed,
            }))
            .unwrap(),
        )
        .unwrap();
        let pooled = crate::cargo_run_target::run_target_path(&primary, id).unwrap();
        fs::create_dir_all(&pooled).unwrap();
        fs::write(pooled.join("CACHEDIR.TAG"), CACHEDIR_SIGNATURE).unwrap();
        let receipt = crate::cargo_pool::lease_file_path(&pooled).unwrap();
        fs::write(&receipt, "{}").unwrap();
        if id.ends_with('3') {
            fs::write(pooled.join("notes-basic-analysis"), "retain").unwrap();
        }
        expected.push((tree, target, pooled, receipt, reason, run));
    }
    let orphan = crate::cargo_run_target::run_target_path(&primary, "run-00000004").unwrap();
    fs::create_dir_all(&orphan).unwrap();
    fs::write(orphan.join("CACHEDIR.TAG"), CACHEDIR_SIGNATURE).unwrap();
    let cleanup = Cleanup {
        state: &state,
        guards: Guards::default(),
        units: vec![],
        refresh_guards: None,
        end: Instant::now() + Duration::from_secs(30),
        cargo_inventory: None,
        in_use: &|_, _| Ok(false),
    };
    let mut report = Report::default();
    reap_run_targets(&cleanup, &[], &[primary], &mut report);
    for (tree, target, pooled, receipt, reason, run) in expected {
        assert!(tree.exists() && run.join("record.json").exists());
        assert_eq!(target.exists(), reason.is_some(), "{report:?}");
        assert_eq!(pooled.exists(), reason.is_some(), "{report:?}");
        assert_eq!(receipt.exists(), reason.is_some(), "{}", receipt.display());
        if let Some(reason) = reason {
            assert!(
                report
                    .skipped
                    .contains(&format!("{}{reason}", pooled.display())),
                "{report:?}"
            );
        }
    }
    assert!(orphan.exists(), "{report:?}");
    assert_eq!(report.actions.len(), 2, "{report:?}");
    assert!(
        report
            .skipped
            .contains(&format!("{}: no terminal run owner", orphan.display())),
        "{report:?}"
    );
}

/// Host-sync reports the writer mode and still reclaims verified caches on a settings fault.
#[test]
fn host_sync_reports_the_hand_writer_mode() {
    const CASE: &str = "PG_TEST_FINISHED_TARGETS_MODE";
    if let Some(case) = std::env::var_os(CASE) {
        let state = crate::cleanup_policy::site_state().unwrap();
        let receipt = state.join("host-sync-reap.json");
        if matches!(case.to_str().unwrap(), "invalid" | "unreadable" | "both") {
            if case == "both" {
                fs::create_dir(&receipt).unwrap();
            }
            let report = reap_finished_targets().unwrap();
            assert!(report
                .error
                .as_deref()
                .unwrap()
                .contains("hand-writer settings unavailable"));
            assert!(report.freed_bytes > 0, "{report:?}");
            assert!(!state.join("runs/run-00000001/worktree/target").exists());
            assert!(state.join("writers/clone/target").is_dir());
            if case == "both" {
                let log = crate::automatic_reap::hand_writer_summary(&report);
                assert!(
                    log["error"]
                        .as_str()
                        .unwrap()
                        .contains("hand-writer settings unavailable"),
                    "{log:?}"
                );
                assert!(
                    log["kept"][0]
                        .as_str()
                        .unwrap()
                        .contains("host-sync reap report unavailable"),
                    "{log:?}"
                );
                assert!(receipt.is_dir());
                return;
            }
            let persisted: serde_json::Value =
                serde_json::from_slice(&fs::read(receipt).unwrap()).unwrap();
            assert_eq!(
                persisted["report"]["error"],
                report.error.as_deref().unwrap()
            );
            assert_eq!(persisted["report"]["freed_bytes"], report.freed_bytes);
            assert!(
                report
                    .skipped
                    .iter()
                    .all(|line| !line.contains("/writers/")),
                "{report:?}"
            );
            return;
        }
        let report = reap_finished_targets().unwrap();
        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(receipt).unwrap()).unwrap();
        let report_only = case == "report";
        assert_eq!(report.dry_run, report_only, "{report:?}");
        assert_eq!(persisted["report"]["dry_run"], report_only);
        assert_eq!(
            crate::automatic_reap::hand_writer_summary(&report)["report_only"],
            report_only
        );
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let pins = root.join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let seed = root.join("seed");
    fs::create_dir(&seed).unwrap();
    git(&seed, &["init", "-b", "main"]);
    fs::write(seed.join(".gitignore"), "target/\n").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-m", "base"]);
    for (case, apply) in [
        ("report", None),
        ("apply", Some("1")),
        ("invalid", Some("1")),
        ("both", Some("1")),
        ("unreadable", Some("1")),
    ] {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "disk_hygiene::finished_targets::tests::host_sync_reports_the_hand_writer_mode",
            ])
            .env_clear()
            .env(CASE, case)
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", &root)
            .env("PLANGRAPH_SPAWN_STATE", &root)
            .env("PG_PINS", &pins);
        if let Some(value) = apply {
            command.env("PLANGRAPH_HAND_WRITER_APPLY", value);
        }
        if matches!(case, "invalid" | "unreadable" | "both") {
            let run = root.join("runs/run-00000001");
            fs::create_dir_all(&run).unwrap();
            let tree = run.join("worktree");
            if !tree.exists() {
                git(
                    &seed,
                    &["worktree", "add", "--detach", tree.to_str().unwrap()],
                );
                fs::create_dir_all(root.join("writers/clone")).unwrap();
                cache(&root.join("writers/clone"));
            }
            cache(&tree);
            fs::write(
                run.join("record.json"),
                serde_json::json!({"status": "completed", "cwd": tree, "repo": seed}).to_string(),
            )
            .unwrap();
            let settings = root.join(".config/plangraph");
            fs::create_dir_all(&settings).unwrap();
            let settings = settings.join("hand-writer-reaper.env");
            if case != "unreadable" {
                fs::write(&settings, "invalid\n").unwrap();
            } else {
                fs::remove_file(&settings).unwrap();
                fs::create_dir(&settings).unwrap();
            }
            let inventory = serde_json::json!({
                "version": 1, "cwds": [root.as_os_str().as_encoded_bytes()],
                "open_paths": [], "cargo_targets": []
            });
            let reader = crate::executable_test_support::write_script(
                &root,
                "reader",
                &format!("#!/bin/sh\nprintf '%s' '{inventory}'\n"),
            );
            command
                .env("PLANGRAPH_HAND_WRITER_ROOTS", root.join("writers"))
                .env("PG_PROCESS_INVENTORY", "reader")
                .env("PG_PROCESS_CWD_READER", reader);
        }
        if case == "both" {
            fs::remove_file(root.join("host-sync-reap.json")).unwrap();
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed;"),
            "{case}: {output:?}"
        );
        if case == "both" {
            fs::remove_dir(root.join("host-sync-reap.json")).unwrap();
        }
    }
}
