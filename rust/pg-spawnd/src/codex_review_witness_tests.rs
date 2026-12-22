use super::*;
use pg_worker_core::{
    review_split::{evaluate_review_join, ReviewManifest, ReviewPart, SeatVerdict},
    run::record::{new_job_id, new_run_id, Status},
};

#[test]
fn codex_review_witness_requires_the_attempts_own_session_and_model() {
    let dir = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let manifest = ReviewManifest {
        base: "base".into(),
        head: head.clone(),
        criteria_digest: "criteria".into(),
        parts: [None, Some("integration".into())]
            .into_iter()
            .enumerate()
            .map(|(index, name)| ReviewPart {
                name,
                dependency_digest: "deps".into(),
                paths: vec!["sample.rs".into()],
                hunks: vec![],
                changed_lines: 1,
                file_count: 1,
                digest: format!("patch-{index}"),
            })
            .collect(),
    };
    let leg = json!({"id":CODEX_REVIEW_LEG,"model":CODEX_REVIEW_LEG,
                     "harness":"codex","family":"gpt"});
    let job = new_job_id();
    let base = json!({"role":"review","head_sha":head,"job_id":job,"exit_code":0,"card_hash":"fixture-card",
        "attempts":[{"leg":leg,"status":"running"}],
        "review_group":{"head":head,"index":1,"manifest_digest":manifest.digest(),"patch_digest":"patch-0"}});
    let mut launch: LaunchSpec = serde_json::from_value(json!({
        "argv":["codex","exec","--model",CODEX_REVIEW_MODEL,"-"],
        "cwd":dir.path(),"env":{"CODEX_HOME":dir.path()},"stdin":null
    }))
    .unwrap();
    let session = "11111111-1111-4111-8111-111111111111";
    let other = "22222222-2222-4222-8222-222222222222";
    let day = dir.path().join("sessions/2026/01/01");
    fs::create_dir_all(&day).unwrap();
    let rollout = day.join(format!("rollout-fixture-{session}.jsonl"));
    let answer = format!("HEAD: {head}\nFILES READ: sample.rs\nTEST-GAMING: no\nVERDICT: PASS\n");
    let stdout = [
        json!({"type":"thread.started","thread_id":session}),
        json!({"type":"item.completed","item":{"type":"agent_message","text":answer}}),
        json!({"type":"turn.completed"}),
    ]
    .map(|event| event.to_string())
    .join("\n");
    let companion = json!({
        "run_id":new_run_id(), "status":"completed", "role":"review", "exit_code":0,
        "head_sha":head, "served_model":"fixture-muse", "served_family":"muse",
        "chosen_leg":{"id":"opencode-go-muse-ember","family":"muse"},
        "witness_kind":"response-side-gateway-call-log",
        "review_group":{"head":head,"index":2,"manifest_digest":manifest.digest(),"patch_digest":"patch-1"},
        "stdout_tail":answer,
    });
    let join = |seat: &Value| {
        evaluate_review_join(
            &manifest,
            &head,
            &["anthropic".into()],
            [seat, &companion],
            [],
            &Value::Null,
            1,
        )
        .unwrap()
    };
    for (session_meta, model, current_job, delta, number, expected) in [
        (None, CODEX_REVIEW_MODEL, job.clone(), 1, 1, false),
        (Some(other), CODEX_REVIEW_MODEL, job.clone(), 1, 1, false),
        (Some(session), "gpt-other", job.clone(), 1, 1, false),
        (Some(session), CODEX_REVIEW_MODEL, new_job_id(), 1, 2, false),
        (Some(session), CODEX_REVIEW_MODEL, job.clone(), -1, 1, false),
        (Some(session), CODEX_REVIEW_MODEL, job.clone(), 1, 1, true),
        (Some(session), CODEX_REVIEW_MODEL, job.clone(), 1, 2, true),
    ] {
        let attempt = Attempt::prepare(&mut launch, &leg, &job, &base).unwrap();
        assert_eq!(launch.argv[2], "--json");
        if let Some(id) = session_meta {
            let meta = json!({"type":"session_meta","timestamp":
                (attempt.started + chrono::Duration::seconds(delta)).to_rfc3339(),
                "payload":{"id":id,"cwd":dir.path()}});
            let turn = json!({"type":"turn_context","payload":{"model":model,"cwd":dir.path()}});
            fs::write(&rollout, format!("{meta}\n{turn}\n")).unwrap();
        }
        let mut input = base.clone();
        input["job_id"] = json!(current_job);
        input["stdout_tail"] = if number == 2 {
            let (start, tail) = stdout.split_once('\n').unwrap();
            json!(format!(
                "{start}{}partial frame\n{tail}",
                pg_worker_core::run::tail::OMITTED_OUTPUT
            ))
        } else {
            json!(stdout)
        };
        if number == 2 {
            input["attempts"].as_array_mut().unwrap().insert(
                0,
                json!({"leg":{"id":"previous","harness":"opencode"},"status":"failed"}),
            );
        }
        let mut record =
            crate::runs::create(dir.path(), &new_run_id(), "fixture", input, Status::Running)
                .ok()
                .unwrap();
        let finish = crate::review_retry::hook_with_group(
            serde_json::Map::new(),
            leg.clone(),
            number,
            None,
            Default::default(),
            None,
            None,
            (None, Some(attempt)),
        );
        assert!(finish.run(&mut record, Status::Completed).is_none());
        if expected {
            assert_eq!(record.get("served_model"), Some(&json!(CODEX_REVIEW_MODEL)));
            record.set("status", json!("completed"));
        } else {
            assert_eq!(record.get("served_model"), Some(&json!("unwitnessed")));
            assert_eq!(record.status(), Some(Status::Failed));
        }
        let mut row = record.to_value();
        assert_eq!(join(&row).passing_families.contains("openai"), expected);
        let compact = pg_worker_core::review_split::compact_receipt(&json!({
            "manifest":manifest, "manifest_digest":manifest.digest(), "seats":[row, companion],
        }));
        let verdict = pg_worker_core::review_split::validate_review_join(
            &compact,
            &head,
            &["anthropic".into()],
        )
        .unwrap();
        assert_eq!(verdict == SeatVerdict::Pass, expected);
        if expected {
            row["review_group"]["patch_digest"] = json!("other patch");
            assert!(!join(&row).covered.contains(&0));
        }
    }
}
