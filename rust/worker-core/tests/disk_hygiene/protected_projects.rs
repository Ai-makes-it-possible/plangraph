use super::*;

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
    for path in [&tree, &tree.join(".git"), &tree.join(".gitignore")] {
        fs::File::open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(4 * 86_400))
            .unwrap();
    }
    tree
}

/// Reader failure leaves only locally owned, clean worktrees with a merged tip eligible.
#[test]
fn unavailable_process_reader_keeps_live_and_unmerged_runs_but_sweeps_merged_runs() {
    let (tmp, repo, _) = fixture();
    let state = tmp.path().join("state");
    let merged = run_checkout(&repo, &state, "run-merged");
    let live = run_checkout(&repo, &state, "run-live");
    let unmerged = run_checkout(&repo, &state, "run-unmerged");
    let busy = run_checkout(&repo, &state, "run-busy");
    let pinned = run_checkout(&repo, &state, "run-pinned");
    let at_base = run_checkout(&repo, &state, "run-at-base");
    let base = pg_worker_core::disk_hygiene::git(&repo, &["rev-parse", "HEAD"]).unwrap();
    git(&merged, &["commit", "--allow-empty", "-m", "merged"]);
    let head = pg_worker_core::disk_hygiene::git(&merged, &["rev-parse", "HEAD"]).unwrap();
    git(
        &repo,
        &["update-ref", "refs/remotes/origin/main", head.trim()],
    );
    git(&unmerged, &["commit", "--allow-empty", "-m", "unmerged"]);
    for tree in [&busy, &pinned, &live] {
        git(tree, &["reset", "--hard", head.trim()]);
    }
    let now = SystemTime::now();
    for tree in [&merged, &live, &unmerged, &busy, &pinned, &at_base] {
        fs::File::open(tree).unwrap().set_modified(now).unwrap();
        let record = tree.parent().unwrap().join("record.json");
        let mut row: serde_json::Value =
            serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
        row["ended"] = serde_json::json!(1_000);
        row["run_kind"] = serde_json::json!("native-codex");
        row["base_sha"] = serde_json::json!(base.trim());
        let tip = pg_worker_core::disk_hygiene::git(tree, &["rev-parse", "HEAD"]).unwrap();
        row["final_head"] = serde_json::json!(tip.trim());
        fs::write(tree.parent().unwrap().join("writer-supervisor.lock"), []).unwrap();
        if tree == &live {
            row["status"] = serde_json::json!("running");
        }
        fs::write(record, row.to_string()).unwrap();
    }
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, serde_json::json!([pinned]).to_string()).unwrap();
    let mut child = Command::new("cat")
        .current_dir(&busy)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let report = pg_worker_core::disk_hygiene::sweep_finished_runs(
        &state,
        &pins,
        now,
        std::time::Instant::now() + Duration::from_secs(20),
        true,
        |_| Err(std::io::Error::other("process reader incompatible")),
    );
    child.stdin.take();
    child.wait().unwrap();
    let report = report.unwrap();
    assert!(!merged.exists(), "{report:?}");
    assert!(live.exists());
    assert!(unmerged.exists());
    assert!(busy.exists());
    assert!(pinned.exists());
    assert!(at_base.exists());
    assert!(state.join("runs/run-merged/record.json").is_file());
}
