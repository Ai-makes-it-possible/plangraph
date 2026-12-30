use super::{
    super::tests::{args, fixture, git, host, services, ITEMS},
    *,
};
use crate::native_writer_host::test_seam;
use pg_worker_core::{
    fast_check_stamp::{self, Check},
    run::chain_record::{Common, Item, Landing},
};
use std::path::PathBuf;

const WRITER: &str = "run-fixture";
const READER: &str = "run-wholeseat";
const ANSWER: &str =
    "FILES READ: fixture.txt\nLOW: fixture note\nNO-CHECK-WEAKENED: fixture.txt\nVERDICT: ACCEPT\n";

struct Fixture {
    _root: tempfile::TempDir,
    actions: Actions,
    head: String,
    stamp: PathBuf,
    seat_path: PathBuf,
    seat: Value,
}

impl Fixture {
    fn new() -> Self {
        let (root, run, tools) = fixture();
        let repo = root.path().join("repo");
        let base = git(&repo, &["rev-parse", "HEAD"]);
        fs::write(repo.join("fixture.txt"), "review this\n").unwrap();
        git(&repo, &["add", "fixture.txt"]);
        git(&repo, &["commit", "-qm", "fixture head"]);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let stamp = fast_check_stamp::publish(
            &repo,
            &head,
            &[Check {
                label: "fixture".into(),
                rc: 0,
                seconds: 0.0,
            }],
        )
        .unwrap();
        let basis = json!({
            "base": base, "diff_base": base, "head": head, "mode": "current",
            "main": base, "observed_main": base, "upstream_floor": base,
        });
        let record = json!({
            "run_id": WRITER, "run_kind": "native-codex", "role": "implement",
            "host": "fixture", "status": "running", "final_head": head,
            "review_base": basis, "fast_checks": {"head": head, "status": "passed", "review_base": basis}
        });
        let args = args(&run, &repo, &run.join("brief.md"), &tools.join("pg"), &base);
        let mut services = services(root.path(), &run, &tools, &base);
        services.claim_path = run.join("chain/admission.json");
        chain_record::write(
            root.path(),
            &Receipt {
                common: Common {
                    schema: 1,
                    batch_id: "admitted-batch".into(),
                    writer_run_id: WRITER.into(),
                    repository: "demo/repo".into(),
                    items: vec![Item {
                        key: ITEMS[0].into(),
                        revision: "admitted-revision".into(),
                    }],
                    time: chrono::Utc::now(),
                    attempt: 1,
                    state: "admitted".into(),
                    reason: None,
                },
                detail: Admission {
                    claimant: "fixture".into(),
                    epochs: ITEMS.map(|key| (key.into(), 7)).into(),
                    launch_claimed: Some(ITEMS.map(str::to_owned).into()),
                    run_bound: false,
                    implicit_launch: None,
                    computer: "fixture".into(),
                    branch: "refs/heads/lane/fixture".into(),
                    base_commit: base,
                    reserved_head: None,
                },
            },
        )
        .unwrap();
        let actions = Actions::new(
            host(root.path(), &run, &repo, &tools),
            record,
            services,
            &args,
            "lane/fixture".into(),
        );
        // The native review also checks the receipt in its own worktree's Git directory.
        let native_stamp = actions.host.stamp(&head).unwrap();
        fs::create_dir_all(native_stamp.parent().unwrap()).unwrap();
        let receipt = fs::read_to_string(&stamp).unwrap();
        let skips = crate::native_writer_host::review::native_skips("", "");
        fs::write(
            native_stamp,
            format!("{}\n{skips}", receipt.trim_end_matches('\n')),
        )
        .unwrap();
        let seat_path = root.path().join("runs").join(READER).join("record.json");
        fs::create_dir_all(seat_path.parent().unwrap()).unwrap();
        let seat = json!({
            "run_id": READER, "role": "review", "native_writer_run": WRITER, "head_sha": head,
            "review_base": basis, "status": "completed", "exit_code": 0, "host": "reader-fixture",
            "served_family": "anthropic", "chosen_leg": {"id": "fixture-leg"},
            "rendered_review_answer": ANSWER,
        });
        let accepted = json!({
            "run_id": READER, "head": head, "host": "reader-fixture", "verdict": "ACCEPT",
            "leg": "fixture-leg", "served_family": "anthropic", "text": ANSWER,
        });
        fs::write(
            root.path().join("group-result.json"),
            json!({
                "run_id": READER, "head": head, "verdict": "ACCEPT", "text": ANSWER,
                "seat_group": format!("seats-{}", "a".repeat(32)),
                "seat_run_ids": [READER], "seats": [accepted],
            })
            .to_string(),
        )
        .unwrap();
        Self {
            _root: root,
            actions,
            head,
            stamp,
            seat_path,
            seat,
        }
    }

    fn review(&mut self) -> Review {
        fs::write(&self.seat_path, self.seat.to_string()).unwrap();
        let argv = vec![
            std::env::current_exe()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            "--exact".into(),
            format!(
                "{}::accepted_group_stand_in",
                module_path!().split_once("::").unwrap().1
            ),
            "--nocapture".into(),
        ];
        let _ports = test_seam::install(None, Some(argv));
        self.actions
            .review_claimed(&self.head, self.stamp.to_str().unwrap())
            .unwrap()
    }

    fn vote(&self) -> Option<Receipt<Vote>> {
        chain_record::read(&self.actions.host.state, WRITER).unwrap()
    }
}

#[test]
fn accepted_group_stand_in() {
    let Ok(head) = std::env::var("PLANGRAPH_STAND_IN_REVIEW_HEAD") else {
        return;
    };
    let cwd = std::env::current_dir().unwrap();
    let group = record_file::read_json(&cwd.parent().unwrap().join("group-result.json")).unwrap();
    assert_eq!(group["head"], head);
    println!("{group}");
}

#[test]
fn native_review_publishes_the_admitted_whole_range_vote_once() {
    let mut fixture = Fixture::new();
    let accepted = fixture.review();
    assert!(matches!(accepted.verdict, Verdict::Accept));
    assert_eq!(accepted.review, READER);
    let vote = fixture
        .vote()
        .expect("native review should publish vote.json");
    assert_eq!(vote.common.state, "accepted");
    assert_eq!(vote.common.writer_run_id, WRITER);
    assert_eq!(vote.common.repository, "demo/repo");
    assert_eq!(vote.common.batch_id, "admitted-batch");
    assert_eq!(vote.common.items[0].revision, "admitted-revision");
    assert_eq!(vote.detail.head, fixture.head);
    assert!(vote.detail.waiting.is_empty());
    let seat = &vote.detail.seats[0];
    assert_eq!(seat.run_id, READER);
    assert_eq!(seat.computer, "reader-fixture");
    assert_eq!(seat.served_family, "anthropic");
    assert_eq!(vote.detail.basis["base"], seat.from);
    assert_eq!(seat.through, fixture.head);
    assert_eq!((seat.high, seat.med, seat.low), (0, 0, 1));
    assert_eq!(seat.guarded_paths, "fixture.txt");
    fixture.review();
    assert_eq!(fixture.vote().unwrap(), vote);
    assert!(
        chain_record::read::<Landing>(&fixture.actions.host.state, WRITER)
            .unwrap()
            .is_none()
    );
}

#[test]
fn native_review_records_refusals_without_minting_a_vote() {
    let cases = [
        ("native_writer_run", json!("run-other")),
        ("head_sha", json!("b".repeat(40))),
        ("review_base", json!({"diff_base": "b".repeat(40)})),
        ("served_family", json!("unwitnessed")),
        ("host", json!("a-different-reader")),
        ("origin_receipt", json!(true)),
        ("review_group", json!({"manifest_digest": "fixture"})),
        ("exit_code", json!(1)),
        (
            "rendered_review_answer",
            json!("HIGH: new finding\nVERDICT: ACCEPT\n"),
        ),
    ];
    let mut fixture = Fixture::new();
    let original = fixture.seat.clone();
    for (field, changed) in cases {
        fixture.seat = original.clone();
        fixture.seat[field] = changed;
        fixture.review();
        assert!(fixture.vote().is_none(), "{field}");
        let record = record_file::read_json(&fixture.actions.host.record_path).unwrap();
        assert_eq!(
            record["batch_vote_refusal"]["head"], fixture.head,
            "{field}"
        );
        assert!(
            record["batch_vote_refusal"]["reason"].is_string(),
            "{field}"
        );
    }

    // Even a matching seat and writer delta cannot vote for the whole range.
    fixture.seat = original;
    let mut basis = fixture.actions.record["review_base"].clone();
    basis["diff_base"] = json!("b".repeat(40));
    fixture.actions.record["review_base"] = basis.clone();
    fixture.actions.record["fast_checks"]["review_base"] = basis.clone();
    fixture.seat["review_base"] = basis;
    fixture.review();
    assert!(fixture.vote().is_none(), "delta");
}

#[path = "native_batch_steps_handover_tests.rs"]
mod handover;
