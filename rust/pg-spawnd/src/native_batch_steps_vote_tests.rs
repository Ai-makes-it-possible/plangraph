use super::{tests::*, *};
use pg_worker_core::{
    review_split::digest,
    run::{chain_record as chain, lifecycle},
};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    thread,
};

const REVIEW: &str = "run-review";
const WRITER: &str = "run-fixture";

/// Run the native action with a local Keeper response and an isolated login.
fn with_keeper(test: impl FnOnce()) {
    let child = "PG_BATCH_VOTE_FIXTURE";
    if std::env::var_os(child).is_some() {
        test();
        return;
    }
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let token = fixture.path().join("token");
    fs::write(&token, "fixture").unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    thread::spawn(move || {
        let body = r#"{"key":"demo:ONE","state":"claimed","claimed_by":"fixture","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}"#;
        for mut stream in server.incoming().map_while(Result::ok) {
            let _ = BufReader::new(&stream)
                .lines()
                .take_while(|line| line.as_ref().is_ok_and(|line| !line.is_empty()))
                .count();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
        .env(child, "1")
        .env("PG_URL", url)
        .env("PG_TOKEN_FILE", token)
        .output()
        .unwrap();
    let passed = String::from_utf8_lossy(&result.stdout).contains("1 passed");
    let diagnostic = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success() && passed, "{diagnostic}");
}

/// Exercise the real admitted review action with its local basis and late-review recovery.
fn exercise(enabled: bool, test: impl FnOnce(&Path, &mut Actions, &str, &str)) {
    with_keeper(|| {
        let (root, run, tools) = fixture();
        let repo = root.path().join("repo");
        let base = git(&repo, &["rev-parse", "HEAD"]);
        fs::write(repo.join("fixture.txt"), "writer change\n").unwrap();
        let message = format!("fixture work\n\nPlan-Item: {}", ITEMS[0]);
        git(&repo, &["commit", "-qam", &message]);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let host = host(root.path(), &run, &repo, &tools);
        fs::create_dir_all(run.join("cargo")).unwrap();
        let record = json!({"run_id":WRITER,"run_kind":"native-codex","status":"running"});
        lifecycle::publish(root.path(), &run.join("record.json"), &record).unwrap();
        let mut services = services(root.path(), &run, &tools, &base);
        services.claim_path = run.join("chain/admission.json");
        let admission: chain::Receipt<chain::Admission> = serde_json::from_value(json!({
            "schema":1,"batch_id":"fixture","writer_run_id":WRITER,"repository":"demo/repo",
            "items":[{"key":ITEMS[0],"revision":"r1"}],"time":chrono::Utc::now(),
            "attempt":1,"state":"admitted","claimant":"fixture","epochs":{(ITEMS[0]):7},
            "launch_claimed":ITEMS,"computer":"fixture","branch":"refs/heads/lane/fixture",
            "base_commit":base
        }))
        .unwrap();
        chain::write(root.path(), &admission).unwrap();
        let args = args(&run, &repo, &run.join("brief"), &tools.join("pg"), &base);
        let mut pins = json!({});
        if enabled {
            pins["publish_review_vote"] = json!(true);
        }
        let mut actions = Actions::new(host, record, services, &args, "lane/fixture".into())
            .with_vote_publisher(&pins);
        actions.claim(&ITEMS.map(str::to_owned)).unwrap();
        let stamp = actions.fast_checks(&head).unwrap().stamp;
        test(root.path(), &mut actions, &head, &stamp);
    });
}

/// An admitted card without the publisher setting leaves the old review path in use.
#[test]
fn publisher_off_keeps_review_and_transport_unchanged() {
    exercise(false, |state, actions, head, stamp| {
        let receipt = actions
            .host
            .basis_pending_path(&actions.record["review_base"], head);
        ready(
            &receipt,
            &json!({"head":head,"run_id":REVIEW,"verdict":"ACCEPT"}),
        );
        assert!(matches!(
            actions.review(head, stamp).unwrap().verdict,
            Verdict::Accept
        ));
        assert!(owned(state).is_null());
        assert!(fs::read_dir(&actions.host.reviews).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("vote-")
        }));
    });
}

/// Supply an already evaluated result to main's existing recovery path.
fn ready(pending: &Path, result: &Value) {
    save(&pending.with_extension("ready.json"), result);
}

/// Seed a local recovery record without advancing the writer page.
fn save(path: &Path, result: &Value) {
    crate::late_review::save_pending(path, result).unwrap();
}

/// Read the owner vote through the lifecycle page used by polling.
fn owned(state: &Path) -> Value {
    lifecycle::page(state, 0).unwrap()["rows"][0]["chain"]["vote.json"].clone()
}

/// Waiting is visible, then an accepted split result replaces it with per-family totals.
#[test]
fn waiting_then_accepted_split_vote_is_small_and_replaces_at_controller() {
    exercise(true, |state, actions, head, stamp| {
        let receipt = actions
            .host
            .basis_pending_path(&actions.record["review_base"], head);
        let review_dir = state.join("runs").join(REVIEW);
        lifecycle::publish(
            state,
            &review_dir.join("record.json"),
            &json!({"run_id":REVIEW,"status":"running","head_sha":head,
                "chosen_leg":{"family":"claude"}}),
        )
        .unwrap();
        crate::late_review::save_pending(
            &receipt,
            &json!({"head":head,"run_id":REVIEW,"expected_end":4102444800_u64}),
        )
        .unwrap();
        assert!(actions.review(head, stamp).is_err());
        let waiting = owned(state);
        assert_eq!(waiting["state"], "waiting");
        assert_eq!(
            waiting["summary"]["reader_families"]["anthropic"]["seats"],
            1
        );
        let controller = tempfile::tempdir().unwrap();
        let transfer = |row: &Value| {
            chain::import(
                controller.path(),
                WRITER,
                "fixture-worker",
                "vote.json",
                row,
                false,
            )
            .unwrap();
        };
        let mut legacy = waiting.clone();
        legacy["items"] = json!([{"key":ITEMS[0],"revision":"r1"}]);
        legacy.as_object_mut().unwrap().remove("summary");
        transfer(&legacy);

        let group = format!("seats-{}", "a".repeat(32));
        let pair = ["run-paira", "run-pairb"];
        for id in pair {
            let row = json!({"run_id":id,"status":"running","head_sha":head,"chosen_leg":{"family":"muse"}});
            save(&state.join(format!("runs/{id}/record.json")), &row);
        }
        let request = json!({"head":head,"run_id":REVIEW,"group":{"seat_group":group,
            "pending_replacement":true,"seats":[{"run_id":REVIEW}]}});
        save(&receipt, &request);
        let replacement = json!({"seat_group":group,"runs":pair,"replaced_run":REVIEW});
        save(
            &state.join(format!("seat-groups/{group}.json")),
            &replacement,
        );
        assert!(actions.review(head, stamp).is_err());
        let replacement = owned(state);
        assert_eq!(
            replacement["summary"]["reader_families"]["meta"]["seats"],
            2
        );
        assert!(replacement["summary"]["reader_families"]["anthropic"].is_null());

        let seats: Vec<_> = (0..40).flat_map(|index| [
            json!({"run_id":format!("run-pass{index}"),"served_family":"anthropic","verdict":"ACCEPT",
                "text":"1. **P1** retained\n- MED retained\n- P2 retained\nFINDING: LOW retained\n```\nFINDING: HIGH example\n```"}),
            json!({"run_id":format!("run-other{index}"),"served_family":"muse","verdict":"ACCEPT"}),
        ]).collect();
        let result = json!({"head":head,"run_id":REVIEW,"verdict":"ACCEPT","seats":seats});
        ready(&receipt, &result);
        assert!(matches!(
            actions.review(head, stamp).unwrap().verdict,
            Verdict::Accept
        ));
        let accepted = owned(state);
        assert_eq!(accepted["state"], "accepted");
        assert_eq!(
            accepted["summary"]["reader_families"]["anthropic"],
            json!({"seats":40,"accepted":40,"high":40,"med":80,"low":40})
        );
        assert_eq!(accepted["summary"]["reader_families"]["meta"]["seats"], 40);
        let vote = state.join("runs").join(WRITER).join("chain/vote.json");
        assert!(fs::metadata(vote).unwrap().len() <= 4096);
        assert!(!accepted.to_string().contains("retained"));
        let sha = accepted["summary"]["review_sha256"].as_str().unwrap();
        assert_eq!(
            sha,
            digest(&fs::read(actions.host.reviews.join(format!("vote-{sha}.json"))).unwrap())
        );
        transfer(&accepted);
        transfer(&waiting);
        let imported = chain::read::<chain::Vote>(controller.path(), WRITER)
            .unwrap()
            .unwrap();
        assert_eq!(imported.common.state, "accepted");

        ready(
            &receipt,
            &json!({"head":head,"verdict":"no_verdict","reason":"NOREVIEW"}),
        );
        assert!(actions.review(head, stamp).is_err());
        let refused = owned(state);
        assert_eq!(refused["reason"], "NOREVIEW");
        assert_eq!(refused["summary"]["reader_families"], json!({}));
        assert!(refused["summary"]["review_run_id"].is_null());
        save(
            &receipt,
            &json!({"head":head,"run_id":REVIEW,"expected_end":4102444800_u64}),
        );
        for _ in 0..2 {
            assert!(actions.review(head, stamp).is_err());
        }
        assert_eq!(owned(state)["state"], "waiting");
        actions
            .finish(4, Some("review attempts exhausted"))
            .unwrap();
        assert_eq!(owned(state)["state"], "refused");
        assert_eq!(owned(state)["reason"], "review attempts exhausted");
    });
}

/// A refused publication after evaluation cannot export an acceptance from the old basis.
#[test]
fn saved_vote_rechecks_moved_main_before_refused_vote() {
    exercise(true, |state, actions, head, stamp| {
        save(
            &actions.host.reviews.join("vote-pending.json"),
            &json!({"basis":actions.record["review_base"],
                "run":{"head":head,"run_id":REVIEW,"verdict":"ACCEPT"}}),
        );

        let repo = &actions.host.cwd;
        git(repo, &["checkout", "-qb", "upstream-test", "origin/main"]);
        fs::write(repo.join("upstream.txt"), "upstream\n").unwrap();
        git(repo, &["add", "upstream.txt"]);
        git(repo, &["commit", "-qm", "advance main"]);
        git(repo, &["push", "-q", "origin", "HEAD:main"]);
        git(repo, &["checkout", "-q", "main"]);
        let fresh = json!(actions.host.prepare_review_base(head).unwrap());
        assert_ne!(fresh, actions.record["review_base"]);
        let mut weak = crate::native_review_verdict::review_record_answer(
            &json!({"verdict":"no_verdict"}),
            "VERDICT: PASS",
            head,
            &["fixture.txt".into()],
        );
        weak["served_family"] = json!("claude");
        weak["run_id"] = json!("run-weak");
        assert_eq!(weak["verdict"], "no_verdict");
        let refused = json!({"head":head,"run_id":"run-refused","verdict":"REQUEST_CHANGES",
            "text":"HIGH fixture finding","seats":[weak]});
        ready(&actions.host.basis_pending_path(&fresh, head), &refused);
        assert!(matches!(
            actions.review(head, stamp).unwrap().verdict,
            Verdict::RequestChanges
        ));
        let vote = owned(state);
        assert_eq!(vote["state"], "refused");
        assert_eq!(vote["basis"], fresh);
        assert_eq!(
            vote["summary"]["reader_families"]["anthropic"]["accepted"],
            0
        );
        assert_eq!(vote["summary"]["review_run_id"], "run-refused");
    });
}

/// Publication failures during either review attempt do not add an attempt or launch a seat.
#[test]
fn vote_write_retry_preserves_first_and_last_review_attempt() {
    use pg_spawnd::step_runner::{Inputs, Limits, Outcome, Runner, StageSink};
    struct StopAfterReview;
    impl StageSink for StopAfterReview {
        fn record(&mut self, _: &BatchSteps) -> Result<(), String> {
            Err("test stopped after review".into())
        }
    }
    for attempt in [1, 2] {
        exercise(true, |state, actions, head, stamp| {
            let pending = actions
                .host
                .basis_pending_path(&actions.record["review_base"], head);
            let result = json!({"head":head,"run_id":REVIEW,"verdict":"ACCEPT"});
            ready(&pending, &result);
            let base = actions.services.base.clone();
            let done = |output: Value| json!({"status":"completed","output":output});
            let rows = |i, step: Value| {
                json!({"step":step,
                "stage":{"step_index":i,"attempt":1,"started_at_ms":0,"ended_at_ms":0}})
            };
            let prefix = json!([
                {"type":"claim","items":ITEMS,"result":done(json!({"claim":"fixture"}))},
                {"type":"worktree","claim":"fixture","base":base,"result":done(json!({"worktree":"fixture"}))},
                {"type":"write","worktree":"fixture","brief":"fixture","result":done(json!({"head":head,"session":"fixture"}))},
                {"type":"fast_checks","head":head,"result":done(json!({"stamp":stamp}))},
                {"type":"review","head":head,"stamp":stamp,"result":{"status":"failed","reason":"no verdict"}}
            ]);
            let prefix = prefix
                .as_array()
                .unwrap()
                .iter()
                .take(3 + attempt as usize)
                .cloned()
                .enumerate()
                .map(|(index, step)| rows(index, step))
                .collect::<Vec<_>>();
            let saved = serde_json::from_value(
                json!({"version":1,"repo":"demo/repo","batch_key":"fixture","rows":prefix}),
            )
            .unwrap();
            let inputs = Inputs {
                repo: "demo/repo".into(),
                batch_key: "fixture".into(),
                items: ITEMS.map(str::to_owned).to_vec(),
                base,
                brief: "fixture".into(),
            };
            let mut runner = Runner::resume(inputs, Limits::default(), saved).unwrap();
            let watermark = state.join("run-lifecycle/published");
            let prior = fs::read(&watermark).unwrap();
            fs::write(&watermark, "broken").unwrap();
            let dir = state.join("runs").join(WRITER).join("chain");
            let kept = actions.host.reviews.join("vote-pending.json");
            let repair = thread::spawn(move || {
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                while std::time::Instant::now() < deadline {
                    if dir.join("vote.json.notify-pending").exists()
                        && pg_worker_core::lockfile::try_lock(&dir.join("lock"))
                            .unwrap()
                            .is_some()
                    {
                        let saved = pg_worker_core::run::record_file::read_json(&kept);
                        fs::write(&watermark, prior).unwrap();
                        assert_eq!(saved.unwrap()["run"], result);
                        return;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                fs::write(&watermark, prior).unwrap();
                panic!("no interrupted vote publication to repair");
            });
            let outcome = runner.run(actions, &mut StopAfterReview, &mut || 1);
            repair.join().unwrap();
            assert!(matches!(outcome, Outcome::NotSaved { .. }));
            assert_eq!(runner.steps().rows.last().unwrap().stage.attempt, attempt);
            assert_eq!(actions.host.reviews_started, 0);
            assert_eq!(owned(state)["state"], "accepted");
        });
    }
}
