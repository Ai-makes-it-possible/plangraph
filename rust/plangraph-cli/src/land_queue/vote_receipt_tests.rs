use super::*;
use crate::keeper_policy::review_vote::Request;
use pg_worker_core::run::chain_record::{write, Receipt, Vote};
use serde_json::json;

/// Both readers accept the same exact-head independent seat and fail closed on corrupt votes.
#[test]
fn queue_and_keeper_read_the_same_exact_head_vote() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join(".local/state/plangraph");
    let run = state.join("runs/run-writer");
    let head = "a".repeat(40);
    let base = "b".repeat(40);
    fs::create_dir_all(&run).unwrap();
    fs::write(
        run.join("record.json"),
        json!({
            "run_id":"run-writer","host":"fixture","role":"implement",
            "status":"waiting","final_head":head
        })
        .to_string(),
    )
    .unwrap();
    let receipt = json!({
        "schema":1,"batch_id":"pick-fixture","writer_run_id":"run-writer",
        "repository":"demo/repo","items":[{"key":"demo:ONE","revision":"r1"}],
        "time":"2026-12-26T12:00:00Z","attempt":1,"state":"accepted",
        "head":head,"basis":{"head":head,"base":base},"writer_families":["openai"],
        "seats":[{"computer":"fixture","run_id":"run-review","served_family":"anthropic",
            "served_model":"claude-sonnet-5-6","from":base,"through":head,
            "verdict":"ACCEPT","high":0,"med":0,"low":0,"guarded_paths":"NO-CHECK-WEAKENED: deploy/unit.service"}],
        "waiting":[]
    });
    let vote: Receipt<Vote> = serde_json::from_value(receipt.clone()).unwrap();
    write(&state, &vote).unwrap();
    let writers = BTreeSet::from(["openai".into()]);
    let keeper = |head: &str| {
        serde_json::from_value::<Request>(json!({
            "state":state,"runs":["run-writer"],"key":"demo:ONE","head":head
        }))
        .unwrap()
        .read()
    };
    let queue = read(home.path(), "demo/repo").unwrap();
    assert!(
        count(
            &queue.reviews[&head],
            &BTreeSet::new(),
            &writers,
            &HashMap::new()
        )
        .counting
    );
    assert_eq!(keeper(&head)[0]["run_id"], "run-review");
    assert_eq!(keeper(&base), json!([]));
    for broken in [
        json!({"schema":2}),
        json!({"head":base}),
        json!({"writer_families":["anthropic"]}),
        json!({"fetched_from":"fixture"}),
    ] {
        let mut invalid = receipt.clone();
        invalid
            .as_object_mut()
            .unwrap()
            .extend(broken.as_object().unwrap().clone());
        fs::write(run.join("chain/vote.json"), invalid.to_string()).unwrap();
        let queue = read(home.path(), "demo/repo").unwrap();
        assert!(queue.damaged.contains(&head));
        assert_eq!(keeper(&head), json!([]));
    }

    fs::write(
        run.join("record.json"),
        json!({
            "run_id":"run-writer","host":"fixture","role":"implement",
            "origin_receipt":true,"status":"completed","final_head":head
        })
        .to_string(),
    )
    .unwrap();
    fs::write(run.join("chain/vote.json"), receipt.to_string()).unwrap();
    assert!(read(home.path(), "demo/repo")
        .unwrap()
        .damaged
        .contains(&head));
    assert_eq!(keeper(&head), json!([]));
    fs::remove_file(run.join("chain/vote.json")).unwrap();
    fs::write(
        run.join("record.json"),
        json!({"run_id":"run-writer","host":"fixture","role":"implement",
            "origin_receipt":true,"status":"running"})
        .to_string(),
    )
    .unwrap();
    chain_record::import(
        &state,
        "run-writer",
        "fixture",
        "vote.json",
        &receipt,
        false,
    )
    .unwrap();
    assert!(read(home.path(), "demo/repo")
        .unwrap()
        .reviews
        .contains_key(&head));
    assert_eq!(keeper(&head)[0]["run_id"], "run-review");
}
