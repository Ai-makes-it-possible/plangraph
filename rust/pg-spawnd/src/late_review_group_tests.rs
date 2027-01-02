use super::*;

/// Carry Python's native Claude serving proof into the stored run and recovered verdict.
#[test]
fn reader_fault_regression_late_python_claude_recovers_serving_proof() {
    let head = "a".repeat(40);
    let answer =
        format!("HEAD: {head}\nFILES READ: src/lib.rs\nTESTS: fixture passed\nVERDICT: ACCEPT");
    for (init, stop, witnessed, journal_unavailable) in [
        (Some("claude-sonnet-5-6"), "end_turn", true, false),
        (Some("claude-sonnet-5-6"), "end_turn", true, true),
        (None, "end_turn", false, false),
        (Some("claude-sonnet-5-6"), "max_tokens", false, false),
        (Some("claude-other"), "end_turn", false, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        let pending = state.join("review.pending.json");
        let run = state.join("runs/run-claudereview");
        fs::create_dir_all(&run).unwrap();
        let log = run.join("live.log");
        let attempt = json!({"status":"completed","served_model":"claude-sonnet-5-6",
            "served_family":"claude","served_witness_reason":"claude structured native model metadata",
            "leg":{"id":"fixture-claude","harness":"claude","family":"claude","model":"requested-claude"}});
        let mut record = attempt.clone();
        record.as_object_mut().unwrap().remove("leg");
        record["run_id"] = json!("run-claudereview");
        record["role"] = json!("review");
        record["exit_code"] = json!(0);
        record["ended"] = json!(100.0);
        record["host"] = json!("fixture");
        record["head_sha"] = json!(head);
        record["live_log"] = json!(log);
        record["chosen_leg"] = attempt["leg"].clone();
        record["plan"] = json!({"legs":[attempt["leg"]]});
        record["attempts"] = json!([attempt]);
        record["stdout_tail"] = json!(answer);
        let path = run.join("record.json");
        fs::write(&path, record.to_string()).unwrap();
        let init = init.map_or_else(String::new, |model| {
            format!(
                "{}\n",
                json!({"type":"system","subtype":"init","model":model})
            )
        });
        let result = json!({"type":"result","subtype":"success","is_error":false,
            "stop_reason":stop,"result":answer});
        fs::write(run.join("claude-stream.jsonl"), format!("{init}{result}\n")).unwrap();
        fs::write(log, format!("fixture stderr\n{init}{result}\n")).unwrap();
        let request = json!({"head":head,"run_id":"run-claudereview",
            "changed_paths":["src/lib.rs"],"expected_leg":"fixture-claude"});
        save_pending(&pending, &request).unwrap();

        if journal_unavailable {
            let journal = state.join("run-lifecycle");
            fs::write(&journal, "").unwrap();
            let vote = recover(state, &pending, &head).unwrap().unwrap();
            assert_eq!(vote["verdict"], "ACCEPT");
            assert_eq!(vote["witness_kind"], "native_harness");
            assert_eq!(
                crate::records::read_record_file(&path).ok().unwrap(),
                record
            );
            fs::remove_file(journal).unwrap();
            save_pending(&pending, &request).unwrap();
        }

        let vote = recover(state, &pending, &head).unwrap().unwrap();
        assert_eq!(vote["verdict"], "ACCEPT", "{vote}");
        let saved = crate::records::read_record_file(&path).ok().unwrap();
        if witnessed {
            let expected = json!({"kind":"native_harness","family":"anthropic",
                "model":"claude-sonnet-5-6","finish_reason":"end_turn"});
            assert_eq!(
                crate::checked_run_result::serving_witness(&saved["attempts"][0]),
                Some(expected)
            );
            for key in [
                "served_family",
                "served_model",
                "witness_kind",
                "finish_reason",
            ] {
                assert_eq!(vote[key], saved[key]);
                assert_eq!(saved[key], saved["attempts"][0][key]);
            }
            let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let leg = json!({"id":"fixture-other","family":"zhipu","harness":"opencode"});
            let second = json!({"run_id":"run-other","role":"review","status":"completed",
                "exit_code":0,"head_sha":head,"host":"fixture","chosen_leg":leg,
                "plan":{"legs":[leg]},"rendered_review_answer":answer});
            for seats in [vec![record.clone()], vec![record.clone(), second]] {
                let group = json!({"seat_group":format!("seats-{}", "b".repeat(32)),"seats":seats});
                let grouped = review_group::verdict(
                    state,
                    &group,
                    &head,
                    &["src/lib.rs".into()],
                    &["openai".into()],
                    Some(&source),
                )
                .unwrap();
                assert_eq!(grouped["verdict"], "ACCEPT");
                for key in [
                    "served_family",
                    "served_model",
                    "witness_kind",
                    "finish_reason",
                ] {
                    assert_eq!(grouped[key], saved[key]);
                    assert_eq!(grouped["seats"][0][key], saved[key]);
                }
            }
        } else {
            assert_eq!(saved, record);
            assert!(vote["witness_kind"].is_null());
        }
    }
}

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

/// A late review with a test gap leaves the resumed writer free to issue a fresh ticket.
#[test]
fn late_review_test_gap_allows_a_fresh_ticket() {
    for background in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let pending = dir.path().join("review-receipt.json");
        save_pending(
            &pending,
            &json!({"head":"abc","run_id":"run-fixture",
            "expected_end":now()+10.0,"changed_paths":["src/lib.rs"]}),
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
        assert!(recover(dir.path(), &pending, "abc").unwrap().is_none());
        let artifact = fs::read_to_string(pending.with_extension("txt")).unwrap();
        assert!(artifact.ends_with("VERDICT: NO_VERDICT\n"), "{artifact}");
        assert!(!pending.exists());
        assert!(!pending.with_extension("ready.json").exists());
    }
}
