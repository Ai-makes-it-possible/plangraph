use super::*;

/// A broken registry leaves an old, published local run eligible for removal.
#[test]
fn registry_outage_preserves_legacy_run_cleanup() {
    const OUTAGE: &str = "PLANGRAPH_TEST_REGISTRY_OUTAGE_CHILD";
    if std::env::var_os(OUTAGE).is_none() {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "protected_projects::registry_outage_preserves_legacy_run_cleanup",
            ])
            .env(OUTAGE, "1")
            .env("PLANGRAPH_WORK_COPY_DSN", "invalid-key=fixture")
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
        return;
    }
    let (tmp, repo, _) = fixture();
    let state = tmp.path().join("state");
    let checkout = run_checkout(&repo, &state, "run-disposable");
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let now = SystemTime::now() + Duration::from_secs(4 * 86_400);
    let report = pg_worker_core::disk_hygiene::sweep_finished_runs(
        &state,
        &pins,
        now,
        std::time::Instant::now() + Duration::from_secs(20),
        true,
        |_| Ok(Default::default()),
    )
    .unwrap();
    assert!(!checkout.exists(), "{report:?}");
    assert!(report
        .skipped
        .iter()
        .any(|line| line.contains("registry unavailable")));
}

/// A linked checkout located outside its protected repository keeps its caches.
#[test]
fn disk_hygiene_keeps_external_worktree_of_protected_project() {
    let (_tmp, repo, root) = fixture();
    let protected = repo.with_file_name("basic-analysis");
    fs::rename(&repo, &protected).unwrap();
    for name in ["pinned", "dirty", "live", "clean"] {
        git(
            &protected,
            &["worktree", "repair", root.join(name).to_str().unwrap()],
        );
    }
    for apply in [false, true] {
        let report = sweep(
            &protected,
            &root,
            &Guards::default(),
            SystemTime::now() + Duration::from_secs(90_000),
            0,
            Thresholds::default(),
            apply,
        )
        .unwrap();
        assert!(root.join("clean/target/cache").is_file());
        assert!(report.actions.is_empty(), "{report:?}");
        assert!(report
            .skipped
            .iter()
            .any(|line| line.contains("protected project")));
    }
}

/// The scheduled Rust reaper finds native worktrees outside the timer's primary repository.
#[test]
fn scheduled_run_reaper_keeps_protected_projects_and_removes_eligible_siblings() {
    let (tmp, repo, _) = fixture();
    let state = tmp.path().join("state");
    let protected = repo.with_file_name("basic-analysis");
    let normal = run_checkout(&repo, &state, "run-disposable");
    git(
        &repo,
        &[
            "clone",
            "--quiet",
            "--no-local",
            ".",
            protected.to_str().unwrap(),
        ],
    );
    let kept = run_checkout(&protected, &state, "run-protected");
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let now = SystemTime::now();
    for apply in [false, true] {
        let end = std::time::Instant::now() + Duration::from_secs(20);
        let report = pg_worker_core::disk_hygiene::sweep_finished_runs(
            &state,
            &pins,
            now,
            end,
            apply,
            |_| Ok(Default::default()),
        )
        .unwrap();
        assert!(kept.exists(), "{report:?}");
        assert_eq!(normal.exists(), !apply, "{report:?}");
        assert!(report
            .actions
            .iter()
            .any(|action| action.contains("run-disposable")));
        assert!(report
            .skipped
            .iter()
            .any(|line| line.contains("protected project")));
        assert!(state.join("runs/run-disposable/record.json").is_file());
    }
}

/// A published lane and an unpublished local branch receive different cleanup decisions.
#[test]
fn scheduled_run_reaper_requires_an_origin_ref_and_logs_published_removal() {
    let (tmp, repo, _) = fixture();
    let state = tmp.path().join("state");
    let published = run_checkout(&repo, &state, "run-published");
    let unpublished = run_checkout(&repo, &state, "run-unpublished");
    for (tree, reference, message) in [
        (&published, "refs/remotes/origin/lane/finished", "published"),
        (&unpublished, "refs/heads/unpublished", "unpublished"),
    ] {
        git(tree, &["commit", "--allow-empty", "-qm", message]);
        git(tree, &["update-ref", reference, "HEAD"]);
        age_checkout(tree);
    }
    git(
        &repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/heads/unpublished",
        ],
    );
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let journal = state.join("cleanup.ndjson");
    for apply in [false, true] {
        let report = pg_worker_core::disk_hygiene::sweep_finished_runs(
            &state,
            &pins,
            SystemTime::now(),
            std::time::Instant::now() + Duration::from_secs(20),
            apply,
            |_| Ok(Default::default()),
        )
        .unwrap();
        assert_eq!(report.actions.len(), 1, "{report:?}");
        assert!(report.actions[0].contains("run-published"), "{report:?}");
        assert!(report
            .skipped
            .iter()
            .any(|line| line.contains("run-unpublished")));
        assert!(unpublished.is_dir());
        assert_eq!(published.is_dir(), !apply);
        assert_eq!(journal.is_file(), apply);
    }
    let contents = fs::read_to_string(journal).unwrap();
    let rows: Vec<serde_json::Value> = contents
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    for (row, event) in rows.iter().zip(["removal-started", "removed"]) {
        assert_eq!(row["event"], event);
        assert_eq!(row["path"].as_str(), published.to_str());
        assert_eq!(row["repo"].as_str(), repo.to_str());
        assert_eq!(row["rule"], "finished-run-worktree");
        assert!(row.get("time").is_some());
    }
}

/// The final probe must keep a checkout whose HEAD changed after publication was checked.
#[test]
fn scheduled_run_reaper_keeps_a_head_changed_during_process_inventory() {
    let (tmp, repo, _) = fixture();
    let state = tmp.path().join("state");
    let tree = run_checkout(&repo, &state, "run-changed");
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let report = pg_worker_core::disk_hygiene::sweep_finished_runs(
        &state,
        &pins,
        SystemTime::now(),
        std::time::Instant::now() + Duration::from_secs(20),
        true,
        |_| {
            git(
                &tree,
                &["commit", "--allow-empty", "-qm", "new local commit"],
            );
            Ok(Default::default())
        },
    )
    .unwrap();
    assert!(tree.is_dir(), "{report:?}");
    assert!(report.actions.is_empty(), "{report:?}");
    assert!(
        report
            .skipped
            .iter()
            .any(|line| line.contains("HEAD changed")),
        "{report:?}"
    );
}

/// Keep a checkout if its only publication evidence disappears during the final inventory.
#[test]
fn scheduled_run_reaper_keeps_a_head_when_its_origin_ref_disappears() {
    let (tmp, repo, _) = fixture();
    let state = tmp.path().join("state");
    let tree = run_checkout(&repo, &state, "run-ref-removed");
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let report = pg_worker_core::disk_hygiene::sweep_finished_runs(
        &state,
        &pins,
        SystemTime::now(),
        std::time::Instant::now() + Duration::from_secs(20),
        true,
        |_| {
            git(&repo, &["update-ref", "-d", "refs/remotes/origin/main"]);
            Ok(Default::default())
        },
    )
    .unwrap();
    assert!(tree.is_dir(), "{report:?}");
    assert!(report.actions.is_empty(), "{report:?}");
    assert!(!state.join("cleanup.ndjson").exists(), "{report:?}");
    assert!(
        report
            .skipped
            .iter()
            .any(|line| line.contains("HEAD has no origin tracking ref")),
        "{report:?}"
    );
}

/// Register an aged, clean terminal worktree with a contained detached head.
fn run_checkout(repo: &Path, state: &Path, id: &str) -> std::path::PathBuf {
    let run = state.join("runs").join(id);
    fs::create_dir_all(&run).unwrap();
    let tree = run.join("worktree");
    git(repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(
        repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            tree.to_str().unwrap(),
        ],
    );
    fs::write(
        run.join("record.json"),
        serde_json::to_vec(&serde_json::json!({"status":"completed","repo":repo,"checkout":tree}))
            .unwrap(),
    )
    .unwrap();
    age_checkout(&tree);
    tree
}

/// Backdate the terminal checkout and its contents past the retention window.
fn age_checkout(tree: &Path) {
    for path in [tree, &tree.join(".git"), &tree.join(".gitignore")] {
        fs::File::open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(4 * 86_400))
            .unwrap();
    }
}

/// A terminal record can own a managed checkout on a different filesystem from the record.
#[test]
fn scheduled_run_reaper_removes_a_managed_checkout_and_counts_its_device() {
    managed_checkout_reap("fixture/runs/run-managed");
}

/// Existing native writers place runs directly under the configured worktree root.
#[test]
fn round2_scheduled_run_reaper_accepts_flat_native_layout() {
    managed_checkout_reap("run-managed");
}

fn managed_checkout_reap(relative: &str) {
    use std::os::unix::fs::MetadataExt;

    let (tmp, repo, _) = fixture();
    let state = tmp.path().join("state");
    let old = run_checkout(&repo, &state, "run-managed");
    let root = tmp.path().join("managed");
    let tree = root.join(relative);
    fs::create_dir_all(tree.parent().unwrap()).unwrap();
    git(
        &repo,
        &[
            "worktree",
            "move",
            old.to_str().unwrap(),
            tree.to_str().unwrap(),
        ],
    );
    age_checkout(&tree);
    let record = serde_json::json!({"status":"completed","repo":repo,"cwd":tree});
    fs::write(
        state.join("runs/run-managed/record.json"),
        record.to_string(),
    )
    .unwrap();
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let device = tree.metadata().unwrap().dev();
    let (report, freed) = pg_worker_core::disk_hygiene::sweep_finished_runs_in(
        &state,
        &pins,
        SystemTime::now(),
        std::time::Instant::now() + Duration::from_secs(120),
        true,
        |_| Ok(Default::default()),
        &[root],
    )
    .unwrap();
    assert_eq!(report.actions.len(), 1, "{report:?}");
    assert!(!tree.exists());
    assert_eq!(freed[&device], report.freed_bytes);
    let log = fs::read_to_string(state.join("cleanup.ndjson")).unwrap();
    assert!(log.contains("finished-run-worktree"));
}

#[test]
fn scheduled_run_reaper_preserves_a_checkout_with_corrupt_restore_objects() {
    let (tmp, repo, _) = fixture();
    let state = tmp.path().join("state");
    let tree = run_checkout(&repo, &state, "run-corrupt");
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let oid = pg_worker_core::git::git(&repo, &["rev-parse", "HEAD:.gitignore"]).unwrap();
    let object = repo.join(".git/objects").join(&oid[..2]).join(&oid[2..]);
    fs::remove_file(&object).unwrap();
    fs::write(object, "invalid object bytes").unwrap();
    let report = pg_worker_core::disk_hygiene::sweep_finished_runs(
        &state,
        &pins,
        SystemTime::now(),
        std::time::Instant::now() + Duration::from_secs(120),
        true,
        |_| Ok(Default::default()),
    )
    .unwrap();
    assert!(tree.is_dir(), "{report:?}");
    assert!(report.actions.is_empty(), "{report:?}");
    assert!(
        report
            .skipped
            .iter()
            .any(|line| line.contains("restore integrity")),
        "{report:?}"
    );
}
