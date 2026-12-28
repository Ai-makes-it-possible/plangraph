use super::tests::fixture::{refusals, Fixture, ITEM, SLUG};
use serde_json::json;
use std::fs;

/// A writer claims to have a batch vote while the review source is under test.
fn store_marker(fixture: &Fixture, head: &str, verdict: &str) {
    let root = fixture
        .home()
        .join(".local/state/plangraph/runs/run-writer");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("record.json"),
        json!({
            "role":"implement","run_id":"run-writer","host":"fixture","item_keys":[ITEM],
            "batch_review_receipts":{"run-review":{
                "run_id":"run-review","head":head,"host":"fixture","verdict":verdict,
                "batch_vote":{"repository":SLUG,"item_keys":[ITEM]}
            }}
        })
        .to_string(),
    )
    .unwrap();
}

#[test]
fn batch_marker_cannot_hide_an_unreadable_record_on_the_head() {
    let mut fixture = Fixture::new();
    let head = fixture.pull(1, &[("src/item.rs", "change")]);
    store_marker(&fixture, &head, "ACCEPT");
    let path = fixture.home().join(".local/state/plangraph/runs/run-bad");
    fs::create_dir_all(&path).unwrap();
    fs::write(
        path.join("record.json"),
        format!(r#"{{"head_sha":"{head}","#),
    )
    .unwrap();
    let result = fixture.run(false).unwrap();
    assert_eq!(refusals(&result, 1), ["unreadable"]);
    assert_eq!(
        result["pulls"][0]["detail"],
        "a damaged run record names this head"
    );
}

#[test]
fn batch_marker_cannot_hide_an_ordinary_high() {
    let mut fixture = Fixture::new();
    let head = fixture.pull(1, &[("src/item.rs", "change")]);
    fixture.review(
        &head,
        "openai",
        "HIGH: None of the callers check the path\nVERDICT: PASS\n",
    );
    store_marker(&fixture, &head, "ACCEPT");
    assert!(refusals(&fixture.run(false).unwrap(), 1).contains(&"high".to_owned()));
}

#[test]
fn an_unusable_batch_receipt_cannot_replace_an_ordinary_vote() {
    let mut fixture = Fixture::new();
    let head = fixture.pull(1, &[("src/item.rs", "change")]);
    fixture.review(&head, "openai", "VERDICT: PASS\n");
    store_marker(&fixture, &head, "REQUEST_CHANGES");
    fixture.run(true);
    assert_eq!(fixture.calls.len(), 1);
}

#[test]
fn ordinary_vote_keeps_its_named_med_result_without_a_batch_vote() {
    let mut fixture = Fixture::new();
    let head = fixture.pull(1, &[("src/item.rs", "change")]);
    fixture.review(
        &head,
        "openai",
        "MED: Missing error context\nVERDICT: REQUEST_CHANGES\n",
    );
    fixture.run(true);
    assert_eq!(fixture.calls.len(), 1);
}
