use super::{tests::*, *};
use pg_worker_core::run::{
    chain_record::{self, Admission, Receipt, Step, Vote, Witness},
    lifecycle,
};
use std::fs;

#[test]
fn batch_vote_replays_a_saved_review_after_a_failed_write() {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let brief = root.path().join("brief.md");
    fs::write(&brief, "fixture prompt\n").unwrap();
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let args = args(&run, &repo, &brief, &tools.join("provider"), &base);
    let record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","host":"fixture",
        "role":"implement","status":"running","repo":repo,"cwd":repo,
        "review_dir":run.join("reviews"),"base_ref":"refs/heads/main",
    });
    lifecycle::publish(root.path(), &run.join("record.json"), &record).unwrap();
    let admission: Receipt<Admission> = serde_json::from_value(json!({
        "schema":1,"batch_id":"fixture","writer_run_id":"run-fixture","repository":"demo/repo",
        "time":chrono::Utc::now(),"attempt":1,"state":"admitted",
        "items":[{"key":ITEMS[0],"revision":"r1"}],
        "claimant":"fixture","computer":"fixture","branch":"refs/heads/lane/fixture",
        "base_commit":base,"epochs":{(ITEMS[0]):7},"launch_claimed":args.items,
    }))
    .unwrap();
    chain_record::write(root.path(), &admission).unwrap();
    let new_actions = |record| {
        let mut actions = Actions::new(
            host(root.path(), &run, &repo, &tools),
            record,
            services(root.path(), &run, &tools, &base),
            &args,
            "lane/fixture".into(),
        );
        actions.claim(&args.items).unwrap();
        actions
    };
    let _stand_ins = super::super::test_seam::install(
        Some(node("turn_stand_in")),
        Some(node("accept_review_stand_in")),
    );
    let mut actions = new_actions(record);
    let written = actions
        .write(repo.to_str().unwrap(), brief.to_str().unwrap())
        .unwrap();
    let checks = actions.fast_checks(&written.head).unwrap();
    let path = run.join("chain/vote.json");
    fs::create_dir(&path).unwrap();
    let interrupted = actions.review(&written.head, &checks.stamp).unwrap_err();
    drop(actions);
    fs::remove_dir(&path).unwrap();
    let saved = pg_spawnd::record_file::read_json(&run.join("record.json")).unwrap();
    assert_eq!(
        saved["batch_vote_review"]["vote"]["state"], "accepted",
        "{interrupted}"
    );
    let checked = root.path().join("runs/run-accept1/checked-review-1.json");
    assert!(checked.is_file());
    let seat_record = checked.with_file_name("record.json");
    let seat_bytes = fs::read(&seat_record).unwrap();
    git(
        &repo,
        &["update-ref", "refs/remotes/origin/main", &written.head],
    );
    let _unavailable = super::super::test_seam::install(None, Some(vec!["false".into()]));
    fs::remove_file(checked).unwrap();
    let mut resumed = new_actions(saved);
    let result = resumed.review(&written.head, &checks.stamp).unwrap();
    assert_eq!(result.review, "run-accept1");
    assert!(matches!(result.verdict, Verdict::Accept));
    let bytes = fs::read(&path).unwrap();
    assert_eq!(resumed.record["review_rounds"], 1);
    assert!(resumed.record.get("batch_vote_review").is_none());
    let controller = tempfile::tempdir().unwrap();
    let mut copy = resumed.record;
    copy["origin_receipt"] = json!(true);
    lifecycle::publish(
        controller.path(),
        &controller.path().join("runs/run-fixture/record.json"),
        &copy,
    )
    .unwrap();
    assert_eq!(fs::read(&seat_record).unwrap(), seat_bytes);
    let page = lifecycle::page(root.path(), 0).unwrap();
    crate::run_owner_client::apply_batch_vote_test_page(controller.path(), "fixture", page);
    let runs = controller.path().join("runs");
    let imported = chain_record::trusted_review_vote(&runs, &copy)
        .unwrap()
        .unwrap();
    assert_eq!(imported, serde_json::from_slice(&bytes).unwrap());
    assert_eq!(imported.detail.witnesses["run-accept1"], Witness::Witnessed);
    assert_eq!(imported.detail.basis["observed_main"], base);
    let seat = &imported.detail.seats[0];
    assert_eq!(seat.high, 0);
    assert!(seat.guarded_paths.contains("tools/ci_commit_gate.py+local"));
    copy["final_head"] = Value::Null;
    assert!(chain_record::trusted_review_vote(&runs, &copy).is_err());
    copy["final_head"] = json!(written.head);
    copy["host"] = json!("other");
    assert!(chain_record::trusted_review_vote(&runs, &copy).is_err());
}

pub(super) fn sealed_seat() {
    let head = std::env::var("PLANGRAPH_STAND_IN_REVIEW_HEAD").unwrap();
    let cwd = std::env::current_dir().unwrap();
    let state = cwd.parent().unwrap();
    let writer =
        pg_spawnd::record_file::read_json(&state.join("runs/run-fixture/record.json")).unwrap();
    let run = "run-accept1";
    let binding = json!({"base_sha":writer["review_base"]["diff_base"],
        "head_sha":head,"diff_sha256":"c".repeat(64)});
    let record = json!({
        "run_id":run,"role":"review","status":"completed","exit_code":0,"head_sha":head,
        "host":"a","item_key":"demo:ONE","checked_review_repository":"demo/repo",
        "checked_review_paths":["tools/ci_commit_gate.py+local"],
        "review_binding":binding,"completion":{"review_binding":binding},
        "attempts":[{"status":"completed","witness_kind":"native_harness",
            "served_family":"anthropic","served_model":"claude-sonnet-5-6","finish_reason":"stop"}],
    });
    let answer = format!(
        "All previous HIGH and MED findings were fixed.\nNO-CHECK-WEAKENED: tools/ci_commit_gate.py+local, fixture.txt\nHEAD: {head}\nFILES READ: fixture.txt:1\n| HIGH | 0 |\nVERDICT: ACCEPT\n"
    );
    let seat = seal_review(state, &record, &answer);
    let verdict = crate::native_writer_host::review_record_verdict(
        state,
        &seat,
        &head,
        &["fixture.txt".into()],
        None,
    )
    .unwrap();
    println!("{verdict}");
}

fn seal_review(state: &Path, record: &Value, answer: &str) -> Value {
    let run = record["run_id"].as_str().unwrap();
    let path = state.join("runs").join(run).join("record.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, record.to_string()).unwrap();
    let mut seat = pg_worker_core::run::record::RunRecord::read(state, run).unwrap();
    crate::checked_run_result::publish(state, &mut seat, record, Some(answer), &Default::default());
    let seat = seat.to_value();
    assert!(seat["checked_review_result"].is_object(), "{seat}");
    fs::write(&path, seat.to_string()).unwrap();
    seat
}
fn draft_for_test(base: &str, head: &str, run: &Value) -> Receipt<Vote> {
    let basis = json!({"head":head,"base":base,"diff_base":base});
    let common = serde_json::from_value(json!({
        "schema":1,"batch_id":"fixture","writer_run_id":"run-writer","repository":"demo/repo",
        "items":[{"key":"demo:ONE","revision":"r1"}],"attempt":1,"time":chrono::Utc::now(),
        "state":"admitted"
    }))
    .unwrap();
    let decision = Actions::review_output(run, head);
    vote::draft(
        common,
        head,
        &basis,
        vec!["openai".into()],
        run,
        decision
            .as_ref()
            .map(|output| output.verdict)
            .map_err(String::as_str),
    )
}

#[test]
fn batch_vote_records_the_action_decision_and_structured_findings() {
    let base = "b".repeat(40);
    let head = "a".repeat(40);
    let text = "All previous HIGH and MED findings were fixed.\n| HIGH | 0 |\nFINDING: HIGH a.rs:1 - remaining\nMED: a.rs:2 - missing\nLOW: a.rs:3 - typo\n> HIGH: quoted\n";
    let review = json!({"run_id":"run-review","host":"fixture","head":head,"verdict":"ACCEPT","text":text,
        "checked_seat":{"base":base,"verdict":"PASS","witness":{"kind":"native_harness",
            "family":"openai","model":"gpt-6.2-sol"}}});

    for (mut result, accepted) in [(review.clone(), true), (review.clone(), false)] {
        if !accepted {
            result["verdict"] = json!("REQUEST_CHANGES");
        }
        let vote = draft_for_test(&base, &head, &result);
        assert_eq!(
            vote.common.state,
            if accepted { "accepted" } else { "refused" }
        );
        assert!(vote.detail.valid(&vote.common));
        let seat = &vote.detail.seats[0];
        assert_eq!((seat.high, seat.med, seat.low), (1, 1, 1));
        assert_eq!(seat.verdict, "ACCEPT");
    }

    let mut unwitnessed = review;
    unwitnessed["checked_seat"] = Value::Null;
    let accepted = draft_for_test(&base, &head, &unwitnessed);
    assert_eq!(accepted.common.state, "accepted");
    assert_eq!(accepted.detail.seats[0].verdict, "unwitnessed");
    assert!(accepted.detail.valid(&accepted.common));
    let mut oversized = accepted;
    oversized.detail.seats[0].computer = "a".repeat(32 * 1024);
    oversized.bound_vote("fixture").unwrap();
    assert_eq!(oversized.common.state, "refused");
    assert_eq!(
        oversized.common.reason.as_deref(),
        Some(chain_record::VOTE_TOO_LARGE)
    );
    assert!(oversized.detail.seats.is_empty());

    unwitnessed["head"] = json!("c".repeat(40));
    let refused = draft_for_test(&base, &head, &unwitnessed);
    assert_eq!(refused.common.state, "refused");
    assert!(refused.detail.seats.is_empty());

    for (run, waiting) in [
        (json!({"head":head,"status":"deferred_to_batch_seat"}), 0),
        (
            json!({"head":head,"status":"review_running","run_id":"run-review"}),
            1,
        ),
        (
            json!({"head":head,"status":"no_verdict","vote_waiting_seats":["run-a","run-b"]}),
            2,
        ),
    ] {
        let vote = draft_for_test(&base, &head, &run);
        assert_eq!(vote.common.state, "waiting");
        assert_eq!(vote.detail.waiting.len(), waiting);
        assert!(vote
            .detail
            .waiting
            .iter()
            .all(|seat| seat.next_try > vote.common.time));
        assert!(vote.detail.valid(&vote.common));
    }
}

#[test]
fn batch_vote_preserves_the_join_mapping_and_original_seal() {
    use pg_worker_core::review_split::{reusable_part_receipts, ReviewManifest};
    let state_var = "PLANGRAPH_BATCH_VOTE_REUSE_STATE";
    let Some(state) = std::env::var_os(state_var) else {
        let state = tempfile::tempdir().unwrap();
        let config = state.path().join("config");
        pg_worker_core::git_test_support::host_registry(&config, state.path(), state.path());
        let outcome = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!(
                    "{}::batch_vote_preserves_the_join_mapping_and_original_seal",
                    module_path!().split_once("::").unwrap().1
                ),
            ])
            .env(state_var, state.path())
            .env("XDG_CONFIG_HOME", config)
            .output()
            .unwrap();
        assert!(
            outcome.status.success()
                && String::from_utf8_lossy(&outcome.stdout).contains("1 passed"),
            "{}",
            String::from_utf8_lossy(&outcome.stdout)
        );
        return;
    };
    let state = Path::new(&state);
    let old: ReviewManifest = serde_json::from_value(json!({
        "base":"b".repeat(40), "head":"a".repeat(40), "criteria_digest":"criteria",
        "parts":[{"paths":["part.rs"],"hunks":[{"paths":["part.rs"],"patch_start":0,
            "patch_end":8,"changed_lines":1}],"changed_lines":1,"file_count":1,
            "digest":"c".repeat(64),"dependency_digest":"callers"},
          {"name":"integration","paths":[],"hunks":[],"changed_lines":0,
            "file_count":0,"digest":"d".repeat(64)}]
    }))
    .unwrap();
    let mut new = old.clone();
    new.head = "e".repeat(40);
    new.parts.swap(0, 1);
    let records = |manifest: &ReviewManifest, index: usize, label: &str| {
        [
            ("muse", "opencode-go-muse-ember"),
            ("subq", "opencode-go-subq-savant"),
        ]
        .map(|(family, leg)| {
            let part = &manifest.parts[index];
            let kind = "response-side-gateway-call-log";
            let model = format!("{family}-reviewer");
            let record = json!({
                "run_id":format!("run-{label}{family}"),"head_sha":manifest.head,
                "role":"review","status":"completed","exit_code":0,"host":"a",
                "item_key":"demo:ONE","checked_review_repository":"demo/repo","verdict":"pass",
                "chosen_leg":{"id":leg,"family":family},"served_model":model,
                "served_family":family,"witness_kind":kind,
                "review_group":{"seat_group":"fixture","head":manifest.head,"base":manifest.base,
                    "manifest_digest":manifest.digest(),"patch_digest":part.digest,
                    "paths":part.paths,"index":index+1,"total":manifest.parts.len()},
                "attempts":[{"status":"completed","witness_kind":kind,"served_family":family,
                    "served_model":model,"finish_reason":"stop"}]
            });
            let answer = format!(
                "HEAD: {}\nFILES READ: part.rs\nTEST-GAMING: no\nVERDICT: ACCEPT\n",
                manifest.head
            );
            let mut sealed = seal_review(state, &record, &answer);
            sealed["rendered_review_answer"] = json!(answer);
            sealed
        })
    };
    let prior = json!({"manifest":old,"seats":records(&old, 0, "old")});
    let reused = reusable_part_receipts(&new, &prior);
    assert_eq!(reused.len(), 2);
    let seats: Vec<_> = reused
        .iter()
        .map(|proof| proof["record"].clone())
        .chain(records(&new, 0, "new"))
        .collect();
    let group = json!({"manifest":new,"manifest_digest":new.digest(),"reuse_manifest":old,
        "reused":reused,"seats":seats});
    let mut live = group.clone();
    live["seats"][3]["status"] = json!("running");
    let pending = crate::native_writer_host::review_group::verdict(
        state,
        &live,
        &new.head,
        &[],
        &["openai".into()],
        None,
    )
    .unwrap();
    let waiting = draft_for_test(&new.base, &new.head, &pending);
    assert_eq!(waiting.common.state, "waiting");
    assert_eq!(waiting.detail.waiting[0].seat, "run-newsubq");
    assert!(waiting.detail.valid(&waiting.common));

    let joined = crate::native_writer_host::review_group::verdict(
        state,
        &group,
        &new.head,
        &[],
        &["openai".into()],
        None,
    )
    .unwrap();
    let mut vote = draft_for_test(&new.base, &new.head, &joined);
    vote.bound_vote("a").unwrap();
    assert_eq!(vote.common.state, "accepted");
    assert_eq!(vote.detail.seats.len(), 4);
    assert_eq!(vote.detail.witnesses.len(), 4);
    for seat in vote.detail.seats.iter().filter(|seat| seat.reuse.is_some()) {
        let reuse = seat.reuse.as_ref().unwrap();
        assert_eq!(
            (&seat.through, &reuse.head, reuse.index),
            (&old.head, &new.head, 2)
        );
        assert_eq!(reuse.manifest_digest, new.digest());
        assert_eq!(seat.part.as_ref().unwrap().manifest_digest, old.digest());
        assert_eq!(seat.part.as_ref().unwrap().index, 1);
        assert_eq!(vote.detail.witnesses[&seat.run_id], Witness::Witnessed);
    }
    assert_eq!(
        vote.detail
            .seats
            .iter()
            .filter(|seat| seat.reuse.is_some())
            .count(),
        2
    );
}
