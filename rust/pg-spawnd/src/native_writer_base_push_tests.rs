use super::*;

/// A refusal from protected policy returns before the native push writes a remote ref.
#[test]
fn writer_provenance_native_push_refuses_before_transport() {
    if super::super::isolate_publication_fixture() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let mut host = local_base_fixture(directory.path());
    host.run_id = "run-localbase".into();
    host.prepare().unwrap();
    let tools = directory.path().join("policy-tools");
    super::super::publication_fixture(&host.cwd, &tools);
    host.tool_path =
        std::env::join_paths(std::iter::once(tools).chain(std::env::split_paths(&host.tool_path)))
            .unwrap()
            .into_string()
            .unwrap();
    git_in(&host.cwd, &["add", "tools", "rust"]);
    git_in(
        &host.cwd,
        &["commit", "-qm", "protected baseline\n\nWriter: fixture"],
    );
    let base = host.git(&["rev-parse", "HEAD"]).unwrap();
    git_in(
        &host.cwd,
        &["update-ref", "refs/remotes/origin/main", &base],
    );
    fs::write(host.cwd.join("tools/ci_commit_gate.py"), []).unwrap();
    git_in(&host.cwd, &["add", "tools/ci_commit_gate.py"]);
    git_in(
        &host.cwd,
        &["commit", "-qm", "candidate\n\nGate-Edit: D-7381"],
    );
    let target = "refs/heads/lane/local-result";
    host.push_ref = Some(target.into());
    host.record_path = host
        .state
        .join("runs")
        .join(&host.run_id)
        .join("record.json");
    fs::create_dir_all(host.record_path.parent().unwrap()).unwrap();
    let origin = directory.path().join("origin.git");
    let resume = |host: &mut Host, mut record: Value| {
        let head = host.git(&["rev-parse", "HEAD"]).unwrap();
        record["final_head"] = json!(head);
        record["push_pending"] = json!(head);
        record["review"] = json!({"head":head,"verdict":"ACCEPT"});
        record["status"] = json!("running");
        native_writer::clear_ended(&mut record, native_writer::RESUME_REOPEN_FIELDS);
        host.save(&record).unwrap();
        host.fast_checks(&head).unwrap();
        assert!(host.stamped(&head));
        let resumed = native_writer::run_resume(host, record, "fixture-session", "retry push");
        let saved = commands::read_record(&host.record_path).unwrap();
        assert_eq!(saved["push_failures"], resumed["push_failures"]);
        assert_eq!(saved["pushed"], resumed["pushed"]);
        resumed
    };
    let deferred = resume(
        &mut host,
        json!({"run_id": "run-localbase", "run_kind": "native-codex", "base_sha": base}),
    );
    assert!(
        deferred["push_failures"][0]["output"]
            .as_str()
            .unwrap()
            .contains("missing Writer trailer"),
        "{deferred}"
    );
    assert!(git_in(
        &origin,
        &["for-each-ref", "--format=%(refname)", target, "refs/notes/"]
    )
    .is_empty());
    git_in(
        &host.cwd,
        &[
            "commit",
            "--amend",
            "-qm",
            "replacement\n\nGate-Edit: D-7381\nWriter: fixture",
        ],
    );
    let replacement = host.git(&["rev-parse", "HEAD"]).unwrap();
    let accepted = resume(&mut host, deferred);
    assert_eq!(accepted["pushed"], target, "{accepted}");
    assert_eq!(git_in(&origin, &["rev-parse", target]), replacement);
    let receipt = pg_worker_core::fast_check_stamp::receipt_ref_for(target);
    assert_eq!(
        git_in(&origin, &["rev-parse", &receipt]),
        git_in(
            &host.cwd,
            &[
                "rev-parse",
                &pg_worker_core::fast_check_stamp::local_receipt_ref(&replacement)
            ]
        )
    );

    let tools = directory.path().join("policy-tools");
    let token = directory.path().join("fixture-token");
    fs::write(&token, "fixture-token").unwrap();
    // This fixture runs in its own process.
    std::env::set_var("PG_URL", "http://127.0.0.1");
    std::env::set_var("PG_TOKEN_FILE", token);
    let row = json!({"key":"demo:PARENT","epoch":7,"claimed_by":"fixture-holder",
        "claim_run_id":"run-parent","state":"claimed","lease_until":"2099-01-01T00:00:00Z"});
    pg_worker_core::executable_test_support::write_ready_executable(
        tools.join("git"),
        r#"#!/bin/sh
for arg do
    if [ "$arg" = ls-remote ] && [ -f "${0%/*}/lose-grant" ]; then
        touch "${0%/*}/grant-lost"
    fi
done
case " $* " in *" --no-replace-objects push "*) touch "${0%/*}/managed-push";; esac
export PATH="${PATH#*:}"
exec git "$@"
"#,
    );
    pg_worker_core::executable_test_support::write_ready_executable(
        tools.join("curl"),
        format!("#!/bin/sh\ncat >/dev/null\nif [ -f \"${{0%/*}}/grant-lost\" ]; then cat \"${{0%/*}}/changed-grant\"; else printf '%s' '{row}'; fi\n"),
    );
    let mut record = commands::read_record(&host.record_path).unwrap();
    record["keeper_parent_principal"] = json!("fixture-holder");
    record["keeper_parent_run_id"] = json!("run-parent");
    record["scope_admissions"] = json!([{"decision":"D-1","add_items":["demo:PARENT"]}]);
    fs::write(&host.record_path, record.to_string()).unwrap();
    let unbound = serde_json::to_string(
        &json!({"key":"demo:PARENT","epoch":7,"claimed_by":"fixture-holder",
        "state":"claimed","lease_until":"2099-01-01T00:00:00Z"}),
    )
    .unwrap();
    fs::write(tools.join("changed-grant"), unbound).unwrap();
    fs::write(tools.join("grant-lost"), "").unwrap();
    host.publish_head(&replacement, "refs/heads/lane/legacy-scope")
        .unwrap();
    fs::remove_file(tools.join("grant-lost")).unwrap();
    let control = host.state.join("run-lifecycle/scope");
    fs::create_dir_all(&control).unwrap();
    fs::write(control.join(&host.run_id), json!({
        "principal":"fixture-holder","parent":"run-parent",
        "grants":{"demo:PARENT":{"key":"demo:PARENT","epoch":7,"claimant":"fixture-holder","run_id":"run-parent"}}
    }).to_string()).unwrap();
    record["scope_admissions"] = json!([{"decision":"D-1","add_items":["demo:PARENT"],
        "grants":[{"key":"demo:PARENT","epoch":7,"claimant":"fixture-holder","run_id":"run-parent"}]}]);
    fs::write(&host.record_path, record.to_string()).unwrap();
    host.publish_head(&replacement, "refs/heads/lane/scope-matches")
        .unwrap();
    assert!(tools.join("managed-push").is_file());
    fs::write(tools.join("lose-grant"), "").unwrap();
    let target = "refs/heads/lane/scope-lost";
    let receipt = pg_worker_core::fast_check_stamp::receipt_ref_for(target);
    for (field, value) in [("claim_run_id", json!("run-replaced")), ("epoch", json!(8))] {
        let mut lost = row.clone();
        lost[field] = value;
        fs::write(tools.join("changed-grant"), lost.to_string()).unwrap();
        let refusal = host.publish_head(&replacement, target).unwrap_err();
        assert!(refusal.contains("demo:PARENT"), "{refusal}");
        fs::remove_file(tools.join("grant-lost")).unwrap();
        assert!(git_in(&origin, &["for-each-ref", target, &receipt]).is_empty());
    }
}

/// The owning host reclaims its admitted cache before pushing the recorded head.
#[test]
fn host_push_reclaims_cargo_after_the_other_build_releases_its_lease() {
    const FIXTURE: &str = "PG_NATIVE_PUSH_CARGO_FIXTURE";
    let Some(root) = std::env::var_os(FIXTURE) else {
        let root = tempfile::tempdir().unwrap();
        let reader = root.path().join("process-reader");
        pg_worker_core::executable_test_support::write_private_executable(
            &reader,
            "#!/bin/sh\nprintf '%s\\n' '[[],false]'\n",
        );
        let mut child = Command::new(std::env::current_exe().unwrap());
        pg_worker_core::git_test_support::configure(&mut child, root.path());
        let result = child
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(FIXTURE, root.path())
            .env("PLANGRAPH_CARGO_TARGET_CAP_GB", "0.0000005")
            .env("PG_PROCESS_INVENTORY", "reader")
            .env("PG_PROCESS_CWD_READER", reader)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && stdout.contains("1 passed; 0 failed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    };
    let dir = tempfile::tempdir_in(root).unwrap();
    let mut host = local_base_fixture(dir.path());
    pg_worker_core::executable_test_support::write_private_executable(
        dir.path().join("codex"),
        "#!/bin/sh\nexit 99\n",
    );
    host.tool_path = std::env::join_paths(
        std::iter::once(dir.path().to_path_buf()).chain(std::env::split_paths(&host.tool_path)),
    )
    .unwrap()
    .into_string()
    .unwrap();
    host.run_id = "run-localbase".into();
    let head = host.prepare().unwrap();
    let target = dir.path().join("cargo-target");
    host.record_path = dir
        .path()
        .join("runs")
        .join(&host.run_id)
        .join("record.json");
    fs::create_dir_all(host.record_path.parent().unwrap()).unwrap();
    let artifact = target.join("debug/artifact");
    fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    fs::write(target.join("debug/.cargo-lock"), []).unwrap();
    let pin = Placement::legacy(target.clone());
    fs::write(&artifact, b"active build output").unwrap();
    host.cargo_slot(&pin).unwrap();
    assert!(
        pg_worker_core::cargo_cache::try_exclusive_lease(&target)
            .unwrap()
            .is_some(),
        "the idle writer does not hold the shared target lease"
    );
    let build = pg_worker_core::cargo_cache::try_shared_lease(&target)
        .unwrap()
        .unwrap();
    pg_worker_core::disk_runtime::pre_push_cargo(&host.cwd, &pin).unwrap();
    assert_eq!(fs::read(&artifact).unwrap(), b"active build output");
    drop(build);

    fs::write(&artifact, [0; 1024]).unwrap();
    let record = json!({
        "run_id": host.run_id, "status": "failed", "exit_code": 7, "base_sha": head,
        "cargo_build": pin, "final_head": head, "push_pending": head,
        "review": {"head": head, "verdict": "ACCEPT"}
    });
    fs::write(&host.record_path, record.to_string()).unwrap();
    host.fast_checks(&head).unwrap();
    assert!(host.stamped(&head));
    let retry = |host: &mut Host, mut record: Value| {
        let attempt = record["resume_number"].as_u64().unwrap_or_default();
        record["resume_number"] = json!(attempt + 1);
        record["status"] = json!("running");
        native_writer::clear_ended(&mut record, native_writer::RESUME_REOPEN_FIELDS);
        host.save(&record).unwrap();
        let result = native_writer::run_resume(host, record, "fixture-session", "retry push");
        let saved = commands::read_record(&host.record_path).unwrap();
        assert!(saved["ledger_error"].is_null(), "{saved}");
        result
    };

    assert!(host
        .push(&head)
        .unwrap_err()
        .contains("not an identified Cargo target"));
    assert!(artifact.exists());
    fs::write(
        target.join("CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55",
    )
    .unwrap();

    let git_dir = target.join(".git");
    git_in(&target, &["init", "-q"]);
    let deferred = retry(&mut host, record);
    assert_eq!(deferred["push_pending"], head);
    assert!(deferred["push_failures"][0]["output"]
        .as_str()
        .unwrap()
        .contains("contains .git"));
    assert!(git_dir.join("HEAD").is_file());
    assert!(artifact.exists());
    fs::rename(git_dir, dir.path().join("preserved-git")).unwrap();

    let build = pg_worker_core::cargo_cache::try_shared_lease(&target)
        .unwrap()
        .unwrap();
    let writer_target = host.cargo_slot(&pin).unwrap().path.clone();
    let deferred = retry(&mut host, deferred);
    assert_eq!(deferred["push_pending"], head);
    assert!(deferred["push_failures"][1]["output"]
        .as_str()
        .unwrap()
        .contains("cache lease held"));
    assert!(artifact.exists());
    assert!(writer_target.is_dir());
    assert!(
        pg_worker_core::cargo_cache::try_exclusive_lease(&writer_target)
            .unwrap()
            .is_some(),
        "host preflight starts after handing off the writer lease"
    );
    let origin = dir.path().join("origin.git");
    let pushed_ref = "refs/heads/phase/local-result";
    assert!(!Command::new("git")
        .arg("-C")
        .arg(&origin)
        .args(["show-ref", "--verify", "--quiet", pushed_ref])
        .status()
        .unwrap()
        .success());
    drop(build);

    let done = retry(&mut host, deferred);
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["pushed"], pushed_ref);
    let saved = commands::read_record(&host.record_path).unwrap();
    assert_eq!(saved["pushed"], pushed_ref);
    assert!(saved["push_pending"].is_null());
    assert!(!artifact.exists());
    assert_eq!(git_in(&origin, &["rev-parse", pushed_ref]), head);
}

/// The review push refuses a worktree that lost its hooks before anything reaches the remote.
#[test]
fn native_push_refuses_a_worktree_without_writer_hooks() {
    if super::super::isolate_publication_fixture() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let mut host = local_base_fixture(directory.path());
    host.run_id = "run-localbase".into();
    host.prepare().unwrap();
    super::super::publication_fixture(&host.cwd, &directory.path().join("policy-tools"));
    git_in(
        &host.cwd,
        &["config", "--local", "--unset", "core.hooksPath"],
    );
    let head = host.git(&["rev-parse", "HEAD"]).unwrap();
    let refusal = host
        .publish_head(&head, "refs/heads/lane/local-result")
        .unwrap_err();
    assert!(refusal.starts_with("writer hooks"), "{refusal}");
    assert!(git_in(
        &directory.path().join("origin.git"),
        &["for-each-ref", "refs/heads/lane/", "refs/notes/"]
    )
    .is_empty());
}
