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
