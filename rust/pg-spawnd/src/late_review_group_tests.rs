use super::*;

#[test]
fn pending_smart_group_resumes_with_the_settled_pair() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let pending = state.join("review.pending.json");
    let group = format!("seats-{}", "a".repeat(32));
    let head = "b".repeat(40);
    let primary = "run-smartseat";
    let receipt_dir = state.join("seat-groups");
    fs::create_dir(&receipt_dir).unwrap();
    let receipt = receipt_dir.join(format!("{group}.json"));
    let write = |id: &str, value: &Value| {
        let path = state.join("runs").join(id);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("record.json"), value.to_string()).unwrap();
    };
    write(
        primary,
        &json!({"run_id":primary,"status":"timeout","head_sha":head}),
    );
    save_pending(
        &receipt,
        &json!({"seat_group":group,"runs":[primary],"pending_replacement":true}),
    )
    .unwrap();
    save_pending(
        &pending,
        &json!({
            "head":head,"run_id":primary,"expected_end":9999999999u64,
            "changed_paths":["src/lib.rs"],"writer_families":["openai"],
            "python_src": Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
            "group":{"seat_group":group,"seats":[{"run_id":primary}],"pending_replacement":true}
        }),
    )
    .unwrap();
    let running = recover(state, &pending, &head).unwrap().unwrap();
    assert_eq!(running["status"], "review_running", "{running}");

    let first = "run-deepseek";
    let second = "run-glm";
    for (id, family, model) in [
        (first, "deepseek", "deepseek-v4-flash"),
        (second, "zhipu", "glm-5.3-flash"),
    ] {
        let leg = json!({"id":id,"family":family,"harness":"opencode","tool_mode":"tools"});
        write(
            id,
            &json!({
                "run_id":id,"role":"review","status":"completed","head_sha":head,
                "host":"fixture-worker","chosen_leg":leg,"exit_code":0,
                "served_family":family,"served_model":model,"plan":{"legs":[leg]},
                "stdout_tail":format!("FILES READ: src/lib.rs:1\nHEAD: {head}\nVERDICT: ACCEPT")
            }),
        );
    }
    save_pending(
        &receipt,
        &json!({"seat_group":group,"runs":[first,second],"replaced_run":primary}),
    )
    .unwrap();
    let result = recover(state, &pending, &head).unwrap().unwrap();
    assert_eq!(result["verdict"], "ACCEPT", "{result}");
    assert_eq!(result["seat_run_ids"], json!([first, second]), "{result}");
    assert_eq!(result["head"], head);
    assert!(!pending.exists());
    assert!(Path::new(result["path"].as_str().unwrap()).is_file());
}

/// A published late result must still verify the selected reader's actual serving family.
#[test]
fn native_review_late_reader_rejects_serving_family_drift() {
    let dir = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let trusted = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let request = json!({"head":head,"run_id":"run-fixture","changed_paths":["lib.rs"],
        "expected_leg":"fixture","reader_family":"google","writer_families":["openai"],
        "python_src":trusted});
    let mut record = json!({"head_sha":head,"run_id":"run-fixture","status":"completed",
        "exit_code":0,"role":"review","host":"fixture",
        "chosen_leg":{"id":"fixture","family":"google","tool_mode":"tools"},
        "rendered_review_answer":format!("FILES READ: lib.rs:1\nHEAD: {head}\nVERDICT: ACCEPT\n")});
    for (served, message) in [
        ("openai", "is a writer family"),
        ("anthropic", "differs from its configured family"),
    ] {
        record["served_family"] = json!(served);
        let result = publish(
            dir.path(),
            &dir.path().join("scope.json"),
            &request,
            &record,
        );
        let error = result.unwrap_err();
        assert!(error.contains(message), "{error}");
    }
}

/// A late review with a test gap leaves the resumed writer free to issue a fresh ticket.
#[test]
fn late_review_test_gap_allows_a_fresh_ticket() {
    for (scoped, background) in [(false, false), (false, true), (true, false), (true, true)] {
        let dir = tempfile::tempdir().unwrap();
        let pending = dir.path().join("review-receipt.json");
        save_pending(
            &pending,
            &json!({"head":"abc","run_id":"run-fixture",
            "expected_end":now()+10.0,"changed_paths":["src/lib.rs"],"scope_request":scoped}),
        )
        .unwrap();
        save_pending(
            &dir.path().join("runs/run-fixture/record.json"),
            &json!({"run_id":"run-fixture","head_sha":"abc","host":"fixture-worker",
                "status":"completed","verdict":"no_verdict","reason":"review_tests_unavailable",
                "stdout_tail":"FILES READ: src/lib.rs\nVERDICT: ACCEPT"}),
        )
        .unwrap();
        if background {
            execute(vec![
                dir.path().display().to_string(),
                pending.display().to_string(),
            ])
            .unwrap();
        }
        let recover = if scoped { recover_scoped } else { recover };
        assert!(recover(dir.path(), &pending, "abc").unwrap().is_none());
        let artifact = fs::read_to_string(pending.with_extension("txt")).unwrap();
        assert!(artifact.ends_with("VERDICT: NO_VERDICT\n"), "{artifact}");
        assert!(!pending.exists());
        assert!(!pending.with_extension("ready.json").exists());
    }
}
