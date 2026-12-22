use super::*;
use pg_worker_core::{
    review_split::{
        evaluate_review_join, ReviewManifest, ReviewPart, SeatVerdict, CODEX_REVIEW_LEG,
    },
    run::{
        capture::{Capture, CaptureCfg, Stream},
        finalize,
        group::StopOutcome,
        livelog::LiveLogCfg,
        record::{new_job_id, new_run_id, Status},
        scrub::Scrubber,
    },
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
    let launch: LaunchSpec = serde_json::from_value(json!({
        "argv":["codex","exec","--model",CODEX_REVIEW_MODEL,"-"],
        "cwd":dir.path(),"env":{"CODEX_HOME":dir.path()},"stdin":null
    }))
    .unwrap();
    let session = "11111111-1111-4111-8111-111111111111";
    let other = "22222222-2222-4222-8222-222222222222";
    let day = dir.path().join("sessions/2026/01/01");
    fs::create_dir_all(&day).unwrap();
    let elsewhere = dir.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let rollout = day.join(format!("rollout-fixture-{session}.jsonl"));
    let answer = format!(
        "The setting max_tokens: u64 is scoped.\nHEAD: {head}\nFILES READ: sample.rs\nTEST-GAMING: no\nVERDICT: PASS\n"
    );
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
    for (session_meta, reported, second, delta, number, files, expected) in [
        (None, session, None, 1, 1, true, false),
        (Some(other), session, None, 1, 1, true, false),
        (Some(session), "invalid", None, 1, 1, true, false),
        (Some(session), session, Some("model"), 1, 1, true, false),
        (Some(session), session, Some("cwd"), 1, 1, true, false),
        (Some(session), session, Some("wrong-job"), 1, 2, true, false),
        (Some(session), session, None, -1, 1, true, false),
        (Some(session), session, None, 1, 1, false, false),
        (Some(session), session, None, 1, 1, true, true),
        (Some(session), session, Some("same"), 1, 2, true, true),
        (Some(session), session, Some("headless"), 1, 1, true, true),
    ] {
        let mut input = base.clone();
        let headless = second == Some("headless");
        if headless {
            input["head_sha"] = Value::Null;
            input["review_group"] = Value::Null;
        }
        let attempt = Attempt::prepare(&launch, &leg, &job, &input).unwrap();
        if second == Some("wrong-job") {
            input["job_id"] = json!(new_job_id());
        }
        assert_eq!(
            launch.argv,
            ["codex", "exec", "--model", CODEX_REVIEW_MODEL, "-"]
        );
        if let Some(id) = session_meta {
            let meta = json!({"type":"session_meta","timestamp":
                (attempt.started + chrono::Duration::seconds(delta)).to_rfc3339(),
                "payload":{"id":id,"cwd":dir.path()}});
            let turn = json!({"type":"turn_context","payload":{"model":CODEX_REVIEW_MODEL,"cwd":dir.path()}});
            let mut transcript = format!("{meta}\n{turn}\n");
            if let Some(second) = second {
                let mut next = turn.clone();
                match second {
                    "model" => next["payload"]["model"] = json!("gpt-other"),
                    "cwd" => next["payload"]["cwd"] = json!(elsewhere),
                    _ => {}
                }
                transcript.push_str(&format!("{next}\n"));
            }
            fs::write(&rollout, transcript).unwrap();
        }
        if number == 2 {
            input["attempts"].as_array_mut().unwrap().insert(
                0,
                json!({"leg":{"id":"previous","harness":"opencode"},"status":"failed",
                       "stderr_tail":"ERROR: HTTP 429: rate limit reached"}),
            );
        }
        let mut record =
            crate::runs::create(dir.path(), &new_run_id(), "fixture", input, Status::Running)
                .ok()
                .unwrap();
        let log = record.path().with_file_name("live.log");
        record.set("live_log", json!(log));
        let capture = Capture::new(CaptureCfg {
            live_log: Some(log),
            live_cfg: LiveLogCfg {
                max: 8192,
                keep: 1024,
                flush_at: 256,
            },
            scrubber: Scrubber::from_env_with_allowlist(&[], [&head]),
        });
        capture.feed(
            Stream::Stderr,
            format!("OpenAI Codex v1\n--------\nsession id: {reported}\n--------\nuser\n")
                .as_bytes(),
        );
        capture.feed(Stream::Stderr, "tool progress\n".repeat(1024).as_bytes());
        let text = if files {
            answer.clone()
        } else {
            answer.replace("FILES READ: sample.rs\n", "")
        };
        capture.feed(
            Stream::Stderr,
            format!("codex\n{text}warning: buffered\ntokens used\n1,234\n").as_bytes(),
        );
        capture.feed(Stream::Stdout, text.as_bytes());
        capture.finish(Stream::Stdout);
        capture.finish(Stream::Stderr);
        let hook = crate::review_retry::hook_with_group(
            serde_json::Map::new(),
            leg.clone(),
            number,
            None,
            Default::default(),
            None,
            None,
            (None, Some(attempt)),
        );
        assert!(finalize::finish(
            &mut record,
            &mut Some(hook),
            0,
            false,
            StopOutcome::Empty,
            Some(&capture)
        )
        .is_none());
        if expected {
            assert_eq!(record.get("served_model"), Some(&json!(CODEX_REVIEW_MODEL)));
            assert_eq!(record.status(), Some(Status::Completed));
            if headless {
                assert!(record.get("completion").is_none());
                assert!(record.get("codex_session_witness").unwrap()["head"].is_null());
                continue;
            }
            assert_eq!(record.get("completion").unwrap()["head_sha"], head);
            let saved = record.to_value();
            assert_eq!(saved["finish_reason"], "stop");
            assert_eq!(
                saved["attempts"][number as usize - 1]["stdout_tail"],
                saved["stdout_tail"]
            );
            let answer = crate::review_artifacts::review_text(dir.path(), &saved).unwrap();
            assert!(answer.contains("VERDICT: PASS"));
        } else if !files {
            assert_eq!(record.status(), Some(Status::Failed));
            assert_eq!(record.get("served_model"), Some(&json!(CODEX_REVIEW_MODEL)));
            assert_eq!(
                record.get("reason"),
                Some(&json!("no_verdict: files_read_missing"))
            );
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
