use super::{tests::*, *};
use pg_spawnd::step_runner::{Inputs, Limits, Outcome, Runner, StageSink};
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

pub(super) const REVIEW: &str = "run-review";
pub(super) const WRITER: &str = "run-fixture";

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
        .env(
            "PYTHONPATH",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src"),
        )
        .output()
        .unwrap();
    let passed = String::from_utf8_lossy(&result.stdout).contains("1 passed");
    let diagnostic = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success() && passed, "{diagnostic}");
}

/// Exercise the real admitted review action with its local basis and late-review recovery.
pub(super) fn exercise(enabled: bool, test: impl FnOnce(&Path, &mut Actions, &str, &str)) {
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
        let record = json!({"run_id":WRITER,"run_kind":"native-codex","status":"running",
            "repo":repo,"tool_path":host.tool_path});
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
        save(&args.request, &json!({"card":{"batch_steps":pins}}));
        let mut actions = Actions::new(host, record, services, &args, "lane/fixture".into())
            .with_vote_publisher(&pins);
        actions.record["batch_steps_file"] = json!(actions.steps);
        actions.claim(&ITEMS.map(str::to_owned)).unwrap();
        let stamp = actions.fast_checks(&head).unwrap().stamp;
        test(root.path(), &mut actions, &head, &stamp);
    });
}

/// An admitted card without the publisher setting leaves the old review path in use.
#[test]
fn publisher_off_keeps_review_and_transport_unchanged() {
    exercise(false, |state, actions, head, stamp| {
        let steps = accepted_review(actions, head, stamp);
        actions.after_checkpoint(&steps);
        assert!(owned(state).is_null());
        assert_eq!(fs::read_dir(&actions.host.reviews).unwrap().count(), 1);
        ready(
            &pending(actions, head),
            &json!({"head":head,"run_id":REVIEW,"verdict":"no_verdict","reason":"NOREVIEW"}),
        );
        assert_eq!(
            actions.review(head, stamp).unwrap_err(),
            "native reviewer did not provide an exact, actionable verdict"
        );
        assert!(actions.record["batch_review_refusal"].is_null());
        assert!(owned(state).is_null());
    });
}

/// A review action can finish before the supervisor has published any vote.
#[test]
fn vote_follows_the_durable_review_checkpoint() {
    exercise(true, |state, actions, head, stamp| {
        let steps = accepted_review(actions, head, stamp);
        assert!(owned(state).is_null());
        let basis = actions.record["review_base"].clone();
        let saved = serde_json::from_slice(&fs::read(&actions.steps).unwrap()).unwrap();
        let mut runner = Runner::resume(
            Inputs {
                repo: steps.repo,
                batch_key: steps.batch_key,
                items: actions.items.clone(),
                base: actions.services.base.clone(),
                brief: "fixture".into(),
            },
            Limits::default(),
            saved,
        )
        .unwrap();
        struct StopBeforePush;
        impl StageSink for StopBeforePush {
            fn before_attempt(&mut self, step: &str, _: usize, _: u32) -> Result<(), String> {
                assert_eq!(step, "push");
                Err("stop after resumed checkpoint".into())
            }
            fn record(&mut self, _: &BatchSteps) -> Result<(), String> {
                panic!("no step runs before reconciliation")
            }
        }
        assert!(matches!(
            runner.run(actions, &mut StopBeforePush, &mut || 1),
            Outcome::NotSaved { .. }
        ));
        assert_eq!(actions.host.reviews_started, 0);
        assert_eq!(owned(state)["state"], "accepted");
        assert_eq!(owned(state)["basis"], basis);
        let path = actions
            .host
            .record_path
            .with_file_name("chain")
            .join("vote.json");
        let bytes = fs::read(&path).unwrap();
        actions.after_checkpoint(runner.steps());
        assert_eq!(fs::read(path).unwrap(), bytes);
    });
}

/// A moved basis cannot publish a saved acceptance or run the review again.
#[test]
fn checkpointed_acceptance_refuses_moved_main_at_publication() {
    exercise(true, |state, actions, head, stamp| {
        let steps = accepted_review(actions, head, stamp);
        let saved = actions.record["batch_review_receipts"][REVIEW].clone();
        git(
            &actions.host.cwd,
            &["update-ref", "refs/remotes/origin/main", head],
        );
        actions.after_checkpoint(&steps);
        assert!(owned(state).is_null());
        assert!(actions.record["vote_write_warning"]
            .as_str()
            .unwrap()
            .contains("base_stale"));
        assert_eq!(actions.record["batch_review_receipts"][REVIEW], saved);
        assert_eq!(actions.host.reviews_started, 0);
    });
}

/// Supply an already evaluated result to main's existing recovery path.
pub(super) fn ready(pending: &Path, result: &Value) {
    save(&pending.with_extension("ready.json"), result);
}

/// Let main recover and checkpoint a sealed acceptance.
pub(super) fn accepted_review(actions: &mut Actions, head: &str, stamp: &str) -> BatchSteps {
    ready(
        &pending(actions, head),
        &json!({"head":head,"run_id":REVIEW,"verdict":"ACCEPT"}),
    );
    let review = actions.review(head, stamp).unwrap();
    assert!(matches!(review.verdict, Verdict::Accept));
    checkpoint(actions, head, stamp, completed(&review.review, "accept"))
}

/// Resolve the fixture's exact-basis late review ticket.
pub(super) fn pending(actions: &Actions, head: &str) -> PathBuf {
    actions
        .host
        .basis_pending_path(&actions.record["review_base"], head)
}

/// Seed a local recovery record without advancing the writer page.
pub(super) fn save(path: &Path, result: &Value) {
    crate::late_review::save_pending(path, result).unwrap();
}

/// Read the owner vote through the lifecycle page used by polling.
pub(super) fn owned(state: &Path) -> Value {
    lifecycle::page(state, 0).unwrap()["rows"][0]["chain"]["vote.json"].clone()
}

/// Build the same ordered checkpoint that the batch sink writes.
fn checkpoint(actions: &Actions, head: &str, stamp: &str, review: Value) -> BatchSteps {
    let done = |output: Value| json!({"status":"completed","output":output});
    let base = &actions.services.base;
    let rows = [
        json!({"type":"claim","items":actions.items,"result":done(json!({"claim":"fixture"}))}),
        json!({"type":"worktree","claim":"fixture","base":base,
            "result":done(json!({"worktree":actions.host.cwd}))}),
        json!({"type":"write","worktree":actions.host.cwd,"brief":"fixture",
            "result":done(json!({"head":head,"session":"fixture"}))}),
        json!({"type":"fast_checks","head":head,"result":done(json!({"stamp":stamp}))}),
        json!({"type":"review","head":head,"stamp":stamp,"result":review}),
    ];
    let rows: Vec<_> = rows.into_iter().enumerate().map(|(index, step)| {
        json!({"step": step, "stage": {"step_index":index,"attempt":1,"started_at_ms":1,"ended_at_ms":1}})
    }).collect();
    let mut steps: BatchSteps = serde_json::from_value(json!({
        "version":1,"repo":"demo/repo","batch_key":"fixture","rows":rows
    }))
    .unwrap();
    if let Ok(prior) = fs::read(&actions.steps) {
        let prior: BatchSteps = serde_json::from_slice(&prior).unwrap();
        if let Some(last) = prior.rows.last() {
            let mut next = steps.rows.pop().unwrap();
            next.stage.attempt = last.stage.attempt + 1;
            steps.rows = prior.rows;
            steps.rows.push(next);
        }
    }
    steps.validate().unwrap();
    save(&actions.steps, &serde_json::to_value(&steps).unwrap());
    save(
        &actions.steps.with_file_name("batch-steps-inputs.json"),
        &json!({
            "files":{"repo":actions.host.cwd,"request":actions.steps.with_file_name("native-request.json"),
                "request_sha256":digest(&fs::read(actions.steps.with_file_name("native-request.json")).unwrap()),"steps":actions.steps,"brief":"fixture",
                "brief_sha256":"fixture","ci_class_command":"fixture","train_join_command":"fixture"},
            "batch_key":steps.batch_key,"repo_slug":steps.repo,"origin":"fixture", "run_id":WRITER,
            "host":"fixture","lane":"fixture","items":actions.items,"base":base,"worktree":actions.host.cwd,
            "steps_sha256":digest(&fs::read(&actions.steps).unwrap())
        }),
    );
    steps
}

/// Encode the main runner's persisted success shape.
fn completed(id: &str, verdict: &str) -> Value {
    json!({"status":"completed","output":{"review":id,"verdict":verdict}})
}

/// Checkpoint a failed action before asking the supervisor to derive its vote.
pub(super) fn failed_review(actions: &mut Actions, head: &str, stamp: &str) -> BatchSteps {
    let why = actions.review(head, stamp).unwrap_err();
    let steps = checkpoint(
        actions,
        head,
        stamp,
        json!({"status":"failed","reason":why}),
    );
    actions.after_checkpoint(&steps);
    steps
}

/// Waiting is visible, then an accepted split result replaces it with per-family totals.
#[test]
fn waiting_then_accepted_split_vote_is_small_and_replaces_at_controller() {
    exercise(true, |state, actions, head, stamp| {
        let receipt = pending(actions, head);
        save(
            &state.join("runs").join(REVIEW).join("record.json"),
            &json!({"run_id":REVIEW,"status":"running","head_sha":head,
                "chosen_leg":{"family":"claude"}}),
        );
        save(
            &receipt,
            &json!({"head":head,"run_id":REVIEW,"expected_end":4102444800_u64}),
        );
        let waiting_step = failed_review(actions, head, stamp);
        let waiting = owned(state);
        assert_eq!(waiting["state"], "waiting");
        let families = |vote: &Value| vote["summary"]["reader_families"].clone();
        assert_eq!(families(&waiting)["anthropic"]["seats"], 1);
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
        save(
            &state.join(format!("seat-groups/{group}.json")),
            &json!({"seat_group":group,"runs":[REVIEW],"pending_replacement":true}),
        );
        save(
            &state.join(format!("runs/{REVIEW}/record.json")),
            &json!({"run_id":REVIEW,"status":"completed","head_sha":head,"ended":2}),
        );
        actions.after_checkpoint(&waiting_step);
        assert_eq!(owned(state)["state"], "waiting");
        assert_eq!(owned(state)["reason"], "review replacement pending");
        assert!(owned(state)["summary"]["review_run_id"].is_null());
        save(
            &state.join(format!("seat-groups/{group}.json")),
            &json!({"seat_group":group,"runs":pair,"replaced_run":REVIEW}),
        );
        actions.after_checkpoint(&waiting_step);
        let replacement = owned(state);
        assert_eq!(replacement["summary"]["review_run_id"], pair[0]);
        assert_eq!(families(&replacement)["meta"]["seats"], 2);
        assert!(families(&replacement)["anthropic"].is_null());
        save(
            &state.join(format!("runs/{}/record.json", pair[0])),
            &json!({"run_id":pair[0],"status":"running","head_sha":"another-head"}),
        );
        actions.after_checkpoint(&waiting_step);
        assert_eq!(owned(state)["summary"]["review_run_id"], pair[1]);
        assert_eq!(families(&owned(state))["meta"]["seats"], 1);

        let seats: Vec<_> = (0..40).flat_map(|index| [
            json!({"run_id":format!("run-pass{index}"),"served_family":"anthropic","verdict":"ACCEPT",
                "text":"1. **P1** retained\n- MED retained\n- P2 retained\nFINDING: LOW retained\n```\nFINDING: HIGH example\n```"}),
            json!({"run_id":format!("run-other{index}"),"served_family":"muse",
                "verdict":if index == 0 {"no_verdict"} else {"ACCEPT"}, "text":"VERDICT: PASS"}),
        ]).collect();
        let result = json!({"head":head,"run_id":REVIEW,"verdict":"ACCEPT","seats":seats});
        ready(&receipt, &result);
        assert!(matches!(
            actions.review(head, stamp).unwrap().verdict,
            Verdict::Accept
        ));
        let steps = checkpoint(actions, head, stamp, completed(REVIEW, "accept"));
        actions.after_checkpoint(&steps);
        let accepted = owned(state);
        assert_eq!(accepted["state"], "accepted");
        assert_eq!(
            families(&accepted)["anthropic"],
            json!({"seats":40,"accepted":40,"high":40,"med":80,"low":40})
        );
        assert_eq!(families(&accepted)["meta"]["seats"], 40);
        assert_eq!(families(&accepted)["meta"]["accepted"], 39);
        let vote = state.join("runs").join(WRITER).join("chain/vote.json");
        assert!(fs::metadata(vote).unwrap().len() <= 4096);
        assert!(!accepted.to_string().contains("retained"));
        let sha = accepted["summary"]["review_sha256"].as_str().unwrap();
        assert_eq!(sha, digest(result.to_string().as_bytes()));
        transfer(&accepted);
        transfer(&waiting);
        let imported = chain::read::<chain::Vote>(controller.path(), WRITER)
            .unwrap()
            .unwrap();
        assert_eq!(imported.common.state, "accepted");
    });
}
