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
    {
        let _unavailable = super::super::test_seam::install(None, Some(vec!["false".into()]));
        assert!(new_actions(saved.clone())
            .review(&written.head, &checks.stamp)
            .is_err());
    }
    git(&repo, &["update-ref", "refs/remotes/origin/main", &base]);
    fs::remove_file(checked).unwrap();
    let mut resumed = new_actions(saved);
    let result = resumed.review(&written.head, &checks.stamp).unwrap();
    assert_eq!(result.review, "run-accept1");
    assert!(matches!(result.verdict, Verdict::Accept));
    let bytes = fs::read(&path).unwrap();
    resumed.record["review"] = json!({"run_id":"run-previous"});
    let repeated = resumed.review(&written.head, &checks.stamp).unwrap();
    assert_eq!(repeated.review, result.review);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(resumed.record["review_rounds"], 1);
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
    copy["final_head"] = Value::Null;
    assert!(chain_record::trusted_review_vote(&runs, &copy).is_err());
    copy["final_head"] = json!(written.head);
    copy["host"] = json!("other");
    assert!(chain_record::trusted_review_vote(&runs, &copy).is_err());
}

#[test]
fn batch_vote_counts_only_checked_answers_for_the_exact_comparison() {
    let base = "b".repeat(40);
    let head = "a".repeat(40);
    let basis = json!({"head":head,"base":base,"diff_base":base});
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let python = || pg_worker_core::writer_families::python_command(Some(&root));
    let accept = format!("HEAD: {head}\nFILES READ: fixture.txt\nVERDICT: ACCEPT\n");
    for (name, family, state) in [
        ("high", "anthropic", "refused"),
        ("refusal", "anthropic", "refused"),
        ("unwitnessed", "anthropic", "waiting"),
        ("writer family", "openai", "refused"),
        ("other head", "anthropic", "refused"),
        ("other basis", "anthropic", "refused"),
        ("contradiction", "anthropic", "refused"),
        ("pending seats", "anthropic", "waiting"),
        ("unassigned", "anthropic", "waiting"),
    ] {
        let mut vote: Receipt<Vote> = serde_json::from_value(json!({
            "schema":1,"batch_id":"fixture","writer_run_id":"run-writer","repository":"demo/repo",
            "items":[{"key":"demo:ONE","revision":"r1"}],"attempt":1,"time":chrono::Utc::now(),
            "state":"admitted","head":head,"basis":basis,"writer_families":["openai"],
            "seats":[],"waiting":[]
        }))
        .unwrap();
        let mut result = json!({"run_id":"run-review","host":"fixture","head":head,
            "verdict":"ACCEPT","text":accept});
        let mut checked = json!({"run_id":"run-review","owner":"fixture","head":head,
            "base":base,"verdict":"PASS","answer":accept,"witness":{"kind":"native_harness",
                "family":family,"model":if family == "openai" {"gpt-6.2-sol"} else {"claude-sonnet-5-6"}}});
        match name {
            "high" => {
                let text = format!("I found a HIGH problem.\n| HIGH | 0 |\nMED: fixture.txt:2 - missing\nLOW: fixture.txt:3 - typo\n> HIGH: quoted\n{accept}");
                result["text"] = json!(text);
                checked["answer"] = json!(text);
            }
            "refusal" => result = json!({"head":head,"verdict":"no_verdict"}),
            "other head" => result["head"] = json!("c".repeat(40)),
            "other basis" => checked["base"] = json!("c".repeat(40)),
            "contradiction" => checked["verdict"] = json!("REQUEST_CHANGES"),
            "pending seats" => {
                result = json!({"head":head,"status":"review_running",
                "seat_run_ids":["run-review","run-other"],"reason":"review running"})
            }
            "unassigned" => result = json!({"head":head,"status":"deferred_to_batch_seat"}),
            _ => {}
        }
        if name != "unwitnessed" {
            result["checked_seat"] = checked;
        }
        vote::populate(&mut vote, &result, &python).unwrap();
        assert_eq!(vote.common.state, state, "{name}");
        assert!(vote.detail.valid(&vote.common), "{name}");
        match name {
            "high" => {
                let seat = &vote.detail.seats[0];
                assert_eq!((seat.high, seat.med, seat.low), (1, 1, 1));
            }
            "unwitnessed" => assert_eq!(vote.detail.seats[0].verdict, "unwitnessed"),
            "other head" => assert!(vote.detail.seats.is_empty()),
            "pending seats" => {
                assert_eq!(vote.detail.waiting.len(), 2);
                assert!(vote
                    .detail
                    .waiting
                    .iter()
                    .all(|seat| seat.next_try > vote.common.time));
            }
            _ => {}
        }
    }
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
        "review_binding":binding,"completion":{"review_binding":binding},
        "attempts":[{"status":"completed","witness_kind":"native_harness",
            "served_family":"anthropic","served_model":"claude-sonnet-5-6","finish_reason":"stop"}],
    });
    let path = state.join("runs").join(run).join("record.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, record.to_string()).unwrap();
    let mut seat = pg_worker_core::run::record::RunRecord::read(state, run).unwrap();
    let answer =
        format!("HEAD: {head}\nFILES READ: fixture.txt:1\n| HIGH | 0 |\nVERDICT: ACCEPT\n");
    crate::checked_run_result::publish(
        state,
        &mut seat,
        &record,
        Some(&answer),
        &Default::default(),
    );
    let seat = seat.to_value();
    fs::write(&path, seat.to_string()).unwrap();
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
