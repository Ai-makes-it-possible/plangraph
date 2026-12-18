#[test]
fn worktree_start_checks_the_disk_floor_before_and_after_prepare() {
    // The first case recovers before creation. The second recovers after creation.
    for samples in [
        [(false, 4), (false, 10), (true, 10)],
        [(false, 10), (true, 4), (true, 10)],
    ] {
        let (root, run, tools) = fixture();
        let repo = root.path().join("repo");
        let worktree = root.path().join("worktree");
        let brief = root.path().join("brief.md");
        fs::write(&brief, "fixture prompt\n").unwrap();
        let provider = tools.join("provider");
        write_private_executable(&provider, "#!/bin/sh\nexit 0\n");
        let base = git(&repo, &["rev-parse", "HEAD"]);
        fs::create_dir_all(run.join("cargo")).unwrap();
        test_seam::disk_samples(samples);
        let record = json!({
            "run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running",
            "repo":repo,"cwd":worktree,"review_dir":run.join("reviews"),
            "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
            "base_ref":"refs/heads/main",
            "cargo_build": Placement::legacy(run.join("cargo")),
        });
        fs::write(run.join("record.json"), record.to_string()).unwrap();
        let args = args(&run, &repo, &brief, &provider, &base);
        let items: Vec<String> = ITEMS.map(str::to_owned).into();
        let mut actions = Actions::new(
            Host::from_request(&request(), &record, run.join("record.json")).unwrap(),
            record.clone(),
            services(root.path(), &run, &tools, &base),
            &args,
            "lane/fixture".into(),
        );
        let claim = actions.claim(&items).unwrap();
        test_seam::check_disk_lock(Some(run.join("record.json")));
        actions.worktree(&claim.claim, &base).unwrap();
        test_seam::check_disk_lock(None);
        assert!(worktree.is_dir());
        let saved =
            crate::native_writer_host::commands::read_record(&run.join("record.json")).unwrap();
        assert_eq!(saved["admitted_base_sha"], base);
        assert_eq!(saved["base_admitted"], true);
        assert_eq!(test_seam::disk_samples_remaining(), Some(0));
        assert_eq!(actions.record["last_capacity_wait"]["phase"], "disk");
    }
}

#[test]
fn review_base_stale_retries_stop_at_the_native_review_try_budget() {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let brief = root.path().join("brief.md");
    fs::write(&brief, "fixture prompt\n").unwrap();
    let provider = tools.join("provider");
    write_private_executable(&provider, "#!/bin/sh\nexit 0\n");
    let head = git(&repo, &["rev-parse", "HEAD"]);
    fs::create_dir_all(run.join("cargo")).unwrap();
    let record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running",
        "repo":repo,"cwd":repo,"review_dir":run.join("reviews"),
        "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
        "base_ref":"refs/heads/main",
        "cargo_build": Placement::legacy(run.join("cargo")),
    });
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    let args = args(&run, &repo, &brief, &provider, &head);
    let items: Vec<String> = ITEMS.map(str::to_owned).into();
    test_seam::install(None, Some(node("stale_review_stand_in")));
    let mut actions = Actions::new(
        host(root.path(), &run, &repo, &tools),
        record.clone(),
        services(root.path(), &run, &tools, &head),
        &args,
        "lane/fixture".into(),
    );
    actions.claim(&items).unwrap();
    let checks = actions.fast_checks(&head).unwrap();
    let error = actions.review(&head, &checks.stamp).unwrap_err();
    assert!(error.contains("base_stale"), "{error}");
    assert_eq!(
        fs::read_to_string(root.path().join("stale-count")).unwrap(),
        "3"
    );
    assert_eq!(actions.record["review_base_retry"]["status"], "base_stale");
    test_seam::install(None, None);
}

#[test]
fn accepted_review_reaches_the_lane_push() {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let brief = root.path().join("brief.md");
    fs::write(&brief, "fixture prompt\n").unwrap();
    let provider = tools.join("provider");
    write_private_executable(&provider, "#!/bin/sh\nexit 0\n");
    write_private_executable(tools.join("gh"), "#!/bin/sh\nprintf '7\\n'\n");
    let head = git(&repo, &["rev-parse", "HEAD"]);
    fs::create_dir_all(run.join("cargo")).unwrap();
    let record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running",
        "repo":repo,"cwd":repo,"review_dir":run.join("reviews"),
        "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
        "base_ref":"refs/heads/main",
        "cargo_build": Placement::legacy(run.join("cargo")),
    });
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    let args = args(&run, &repo, &brief, &provider, &head);
    let items: Vec<String> = ITEMS.map(str::to_owned).into();
    test_seam::install(None, Some(node("accept_review_stand_in")));
    let mut actions = Actions::new(
        host(root.path(), &run, &repo, &tools),
        record.clone(),
        services(root.path(), &run, &tools, &head),
        &args,
        "lane/fixture".into(),
    );
    actions.claim(&items).unwrap();
    let checks = actions.fast_checks(&head).unwrap();
    let accepted = actions.review(&head, &checks.stamp).unwrap();
    assert!(matches!(accepted.verdict, Verdict::Accept));
    let pushed = actions
        .push(&head, &checks.stamp, &accepted.review)
        .unwrap();
    assert_eq!(pushed.pr, 7);
    assert_eq!(
        git(
            &root.path().join("origin.git"),
            &["rev-parse", "refs/heads/lane/fixture"]
        ),
        head
    );
    assert_eq!(actions.record["review"]["verdict"], "ACCEPT");
    assert_eq!(
        actions.record["reviews"][0]["head_acceptance"]["head"],
        head
    );
    test_seam::install(None, None);
}

#[test]
fn failed_batch_finish_then_restart_appends_the_next_resume_number() {
    let (root, run, _) = fixture();
    let base = "1".repeat(40);
    let args = args(
        &run,
        &root.path().join("repo"),
        &root.path().join("brief.md"),
        &root.path().join("provider"),
        &base,
    );
    fs::create_dir_all(run.join("reviews")).unwrap();
    let record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","host":"fixture",
        "status":"running","started":0,"repo":root.path(),"cwd":root.path(),
        "review_dir":run.join("reviews"),"tool_path":"/usr/bin:/bin",
        "base_ref":"refs/heads/main"
    });
    let mut first = Actions::new(
        host(
            root.path(),
            &run,
            &root.path().join("repo"),
            &root.path().join("tools"),
        ),
        record,
        services(root.path(), &run, &root.path().join("tools"), &base),
        &args,
        "lane/fixture".into(),
    );
    first.finish(4).unwrap();

    let mut saved: Value =
        serde_json::from_slice(&fs::read(run.join("record.json")).unwrap()).unwrap();
    saved["batch_steps_file"] = json!(args.steps.clone());
    let mut second = Actions::new(
        host(
            root.path(),
            &run,
            &root.path().join("repo"),
            &root.path().join("tools"),
        ),
        saved,
        services(root.path(), &run, &root.path().join("tools"), &base),
        &args,
        "lane/fixture".into(),
    );
    second.finish(0).unwrap();

    let rows: Vec<Value> = fs::read_to_string(run.join("ledger.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["resume_number"], Value::Null);
    assert_eq!(rows[1]["resume_number"], json!(1));
    assert_eq!(rows[1]["exit_code"], json!(0));
}

/// A failed status probe still settles the run and releases its private build target.
#[test]
fn failed_terminal_status_probe_saves_the_record_and_reclaims_the_target() {
    for incoming in [0, 4] {
        let (root, run, tools) = fixture();
        let repo = root.path().join("repo");
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let mut host = ledger_host(root.path(), &run);
        host.cwd = repo.clone();
        host.repo = repo.clone();
        let primary = root.path().join("cargo");
        fs::create_dir_all(&primary).unwrap();
        let target = host
            .prepare_turn_target(&Placement::legacy(primary))
            .unwrap()
            .to_owned();
        assert!(target.is_dir());
        fs::write(repo.join(".git/index"), b"invalid index").unwrap();
        let reason = host.tracked_changes().unwrap_err();
        let args = args(
            &run,
            &repo,
            &run.join("brief"),
            &tools.join("provider"),
            &head,
        );
        let record = json!({"run_id":"run-fixture","run_kind":"native-codex","started":0,
            "host":"fixture","status":"running","repo":repo,"cwd":repo,"base_sha":head});
        let mut actions = Actions::new(
            host,
            record,
            services(root.path(), &run, &tools, &head),
            &args,
            "lane/fixture".into(),
        );
        let result = actions.finish(incoming);
        let saved = commands::read_record(&run.join("record.json")).unwrap();
        let expected = if incoming == 0 { 7 } else { incoming };
        assert_eq!(saved["exit_code"], expected);
        assert_eq!(saved["status"], "failed");
        assert_eq!(saved["reason"], reason);
        assert!(saved["ended"].is_number());
        let row: Value =
            serde_json::from_str(&fs::read_to_string(run.join("ledger.jsonl")).unwrap()).unwrap();
        assert_eq!(row["exit_code"], expected);
        assert_eq!(row["changed_lines"], 0);
        assert_eq!(result, Ok(expected));
        actions.terminal_replay = true;
        assert_eq!(actions.finish(incoming), Ok(expected));
        assert!(!target.exists());
    }
}

#[test]
fn native_write_review_fix_accept_replays_on_the_same_session_after_restart() {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let repo_text = repo.to_str().unwrap().to_owned();
    let brief = root.path().join("brief.md");
    fs::write(&brief, "fixture prompt\n").unwrap();
    let provider = tools.join("provider");
    write_private_executable(&provider, "#!/bin/sh\nexit 0\n");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    fs::create_dir_all(run.join("cargo")).unwrap();
    let record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running",
        "repo":repo,"cwd":repo,"review_dir":run.join("reviews"),
        "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
        "base_ref":"refs/heads/main",
        "cargo_build": Placement::legacy(run.join("cargo")),
    });
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    let args = args(&run, &repo, &brief, &provider, &base);
    let items: Vec<String> = ITEMS.map(str::to_owned).into();
    test_seam::install(Some(node("turn_stand_in")), Some(node("review_stand_in")));

    let mut actions = Actions::new(
        host(root.path(), &run, &repo, &tools),
        record.clone(),
        services(root.path(), &run, &tools, &base),
        &args,
        "lane/fixture".into(),
    );
    let claim = actions.claim(&items).unwrap();
    let written = actions.write(&repo_text, &brief.to_string_lossy()).unwrap();
    let (head1, session) = (written.head, written.session);
    assert_eq!(session, SESSION);
    let checks = actions.fast_checks(&head1).unwrap();
    let review = actions.review(&head1, &checks.stamp).unwrap();
    assert!(matches!(review.verdict, Verdict::RequestChanges));
    // The first review reported a changed basis; the retry re-ran fast checks and reviewed again.
    assert_eq!(
        fs::read_to_string(root.path().join("review-count")).unwrap(),
        "2"
    );
    assert_eq!(actions.record["review_base_retry"]["status"], "base_stale");
    let fixed = actions.fix(&head1, &session, &review.review).unwrap();
    let head2 = fixed.head;
    assert_ne!(head2, head1);

    let saved: BatchSteps = serde_json::from_value(json!({
        "version":1,"repo":"demo/repo","batch_key":"fixture",
        "rows":[
            {"step":{"type":"claim","items":items.clone(),"result":{"status":"completed","output":{"claim":claim.claim.clone()}}},
             "stage":{"step_index":0,"attempt":1,"started_at_ms":0,"ended_at_ms":0}},
            {"step":{"type":"worktree","claim":claim.claim.clone(),"base":args.base.clone(),
                "result":{"status":"completed","output":{"worktree":repo_text.clone()}}},
             "stage":{"step_index":1,"attempt":1,"started_at_ms":1,"ended_at_ms":1}},
            {"step":{"type":"write","worktree":repo_text.clone(),"brief":brief.to_string_lossy(),
                "result":{"status":"completed","output":{"head":head1.clone(),"session":session.clone()}}},
             "stage":{"step_index":2,"attempt":1,"started_at_ms":2,"ended_at_ms":2}},
            {"step":{"type":"fast_checks","head":head1.clone(),
                "result":{"status":"completed","output":{"stamp":checks.stamp.clone()}}},
             "stage":{"step_index":3,"attempt":1,"started_at_ms":3,"ended_at_ms":3}},
            {"step":{"type":"review","head":head1.clone(),"stamp":checks.stamp.clone(),
                "result":{"status":"completed","output":{"verdict":"request_changes","review":review.review.clone()}}},
             "stage":{"step_index":4,"attempt":1,"started_at_ms":4,"ended_at_ms":4}},
            {"step":{"type":"fix","head":head1,"session":session.clone(),"review":review.review.clone(),
                "result":{"status":"completed","output":{"head":head2.clone()}}},
             "stage":{"step_index":5,"attempt":1,"started_at_ms":5,"ended_at_ms":5}},
        ]
    }))
    .unwrap();
    saved.validate().unwrap();

    let restarted: Value =
        serde_json::from_slice(&fs::read(run.join("record.json")).unwrap()).unwrap();
    let mut resumed = Actions::new(
        host(root.path(), &run, &repo, &tools),
        restarted,
        services(root.path(), &run, &tools, &base),
        &args,
        "lane/fixture".into(),
    );
    resumed.restore(&saved).unwrap();
    assert_eq!(resumed.record["session_id"], SESSION);
    let checks = resumed.fast_checks(&head2).unwrap();
    let accepted = resumed.review(&head2, &checks.stamp).unwrap();
    assert!(matches!(accepted.verdict, Verdict::Accept));
    assert_eq!(accepted.review, "run-review2");
    assert_eq!(resumed.record["session_id"], SESSION);
    test_seam::install(None, None);
}
