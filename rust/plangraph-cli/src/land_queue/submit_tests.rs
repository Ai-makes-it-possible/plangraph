//! The submit step over a fake Keeper, with the trailers of pull requests 1913, 1899 and a full item.
use super::submit::{run, Keeper, Merged, Submitted};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap};

const ME: &str = "queue-login";
const HEAD: &str = "1111111111111111111111111111111111111111";
const NEXT: &str = "2222222222222222222222222222222222222222";
const FULL: &str = "plangraph:LAND-QUEUE-SUBMITS-NAMED-ITEMS";

struct Fake {
    items: RefCell<BTreeMap<String, Value>>,
    calls: RefCell<Vec<String>>,
    evidence_fails: bool,
}

impl Fake {
    fn with(items: &[(&str, Value)]) -> Self {
        Self {
            items: RefCell::new(
                items
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect(),
            ),
            calls: RefCell::default(),
            evidence_fails: false,
        }
    }
    fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }
}

fn claimed(by: &str, epoch: u64, round: u64) -> Value {
    json!({"state": "claimed", "epoch": epoch, "round": round, "claimed_by": by, "delegate": null})
}

impl Keeper for Fake {
    fn whoami(&self) -> Result<String, String> {
        Ok(ME.into())
    }
    fn show(&self, key: &str) -> Result<Value, String> {
        self.items
            .borrow()
            .get(key)
            .cloned()
            .ok_or_else(|| "not_found".to_owned())
    }
    fn add_evidence(&self, key: &str, epoch: u64, head: &str) -> Result<(), String> {
        if self.evidence_fails {
            return Err("evidence_unverified".into());
        }
        self.calls
            .borrow_mut()
            .push(format!("evidence {key} {epoch} {head}"));
        Ok(())
    }
    fn submit(&self, key: &str, epoch: u64, round: u64) -> Result<u64, String> {
        self.calls
            .borrow_mut()
            .push(format!("submit {key} {epoch} {round}"));
        let mut items = self.items.borrow_mut();
        let item = items.get_mut(key).ok_or("not_found")?;
        item["state"] = json!("in_review");
        item["round"] = json!(round + 1);
        Ok(round + 1)
    }
}

fn pull(number: u64, head: &str, trailers: &[&str]) -> Merged {
    Merged {
        number,
        head: head.into(),
        messages: vec![format!("Change\n\nWhy.\n\n{}", trailers.join("\n"))],
        body: String::new(),
    }
}

fn step(keeper: &Fake, dir: &std::path::Path, pulls: &[Merged], act: bool) -> Vec<Value> {
    let mut receipts = Submitted::read(dir).unwrap();
    run(keeper, &mut receipts, pulls, act, 100)
}

#[test]
fn pull_requests_that_name_only_parts_submit_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let keeper = Fake::with(&[
        (
            "plangraph:FEEDER-RECORDS-PLACEMENT-NUMBERS-PER-START",
            claimed(ME, 4, 0),
        ),
        ("plangraph:ONE-PIPELINE-B6", claimed(ME, 1, 0)),
        ("plangraph:ONE-PIPELINE-B6-CLOSING", claimed(ME, 1, 0)),
    ]);
    let pulls = [
        pull(
            1913,
            HEAD,
            &["Plan-Item-Part: plangraph:FEEDER-RECORDS-PLACEMENT-NUMBERS-PER-START"],
        ),
        pull(
            1899,
            NEXT,
            &[
                "Plan-Item-Part: ONE-PIPELINE-B6",
                "Plan-Item-Part: ONE-PIPELINE-B6-CLOSING",
            ],
        ),
    ];
    assert!(step(&keeper, dir.path(), &pulls, true).is_empty());
    assert!(keeper.calls().is_empty());
}

#[test]
fn a_full_item_claimed_by_the_queue_is_submitted_once_per_head() {
    let dir = tempfile::tempdir().unwrap();
    let keeper = Fake::with(&[(FULL, claimed(ME, 4, 0))]);
    let pulls = [pull(1950, HEAD, &[&format!("Plan-Item: {FULL}")])];
    let rows = step(&keeper, dir.path(), &pulls, true);
    assert_eq!(
        keeper.calls(),
        [
            format!("evidence {FULL} 4 {HEAD}"),
            format!("submit {FULL} 4 0")
        ]
    );
    assert_eq!(rows[0]["result"], "submitted");
    assert_eq!(rows[0]["round"], 1);
    // The next tick sees the item in review and the receipt: nothing is sent again.
    assert!(step(&keeper, dir.path(), &pulls, true).is_empty());
    assert_eq!(keeper.calls().len(), 2);
}

#[test]
fn a_new_head_makes_a_new_round() {
    let dir = tempfile::tempdir().unwrap();
    let keeper = Fake::with(&[(FULL, claimed(ME, 4, 0))]);
    step(
        &keeper,
        dir.path(),
        &[pull(1950, HEAD, &[&format!("Plan-Item: {FULL}")])],
        true,
    );
    // The review sent the item back: claimed again under the same epoch, at round 1.
    keeper
        .items
        .borrow_mut()
        .insert(FULL.into(), claimed(ME, 4, 1));
    let rows = step(
        &keeper,
        dir.path(),
        &[pull(1951, NEXT, &[&format!("Plan-Item: {FULL}")])],
        true,
    );
    assert_eq!(keeper.calls()[3], format!("submit {FULL} 4 1"));
    assert_eq!(rows[0]["round"], 2);
}

#[test]
fn a_claim_of_another_session_is_refused_with_its_name_and_not_taken_over() {
    let dir = tempfile::tempdir().unwrap();
    let keeper = Fake::with(&[(FULL, claimed("other-session", 2, 0))]);
    let rows = step(
        &keeper,
        dir.path(),
        &[pull(1950, HEAD, &[&format!("Plan-Item: {FULL}")])],
        true,
    );
    assert!(keeper.calls().is_empty());
    assert_eq!(rows[0]["result"], "claimed-by");
    assert_eq!(rows[0]["by"], "other-session");
    assert_eq!(rows[0]["key"], FULL);
}

#[test]
fn the_delegate_of_a_claim_may_submit() {
    let dir = tempfile::tempdir().unwrap();
    let mut item = claimed("attended-impl-l1", 2, 0);
    item["delegate"] = json!(ME);
    let keeper = Fake::with(&[(FULL, item)]);
    step(
        &keeper,
        dir.path(),
        &[pull(1950, HEAD, &[&format!("Plan-Item: {FULL}")])],
        true,
    );
    assert_eq!(keeper.calls().len(), 2);
}

#[test]
fn an_unclaimed_item_is_refused_and_a_finished_one_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let open =
        json!({"state": "open", "epoch": 1, "round": 0, "claimed_by": null, "delegate": null});
    let done =
        json!({"state": "done", "epoch": 1, "round": 1, "claimed_by": null, "delegate": null});
    let keeper = Fake::with(&[(FULL, open), ("plangraph:OTHER-DONE", done)]);
    let trailers = [
        format!("Plan-Item: {FULL}"),
        "Plan-Item: plangraph:OTHER-DONE".to_owned(),
    ];
    let trailers: Vec<&str> = trailers.iter().map(String::as_str).collect();
    let rows = step(&keeper, dir.path(), &[pull(1950, HEAD, &trailers)], true);
    assert!(keeper.calls().is_empty());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["result"], "not-claimed");
    assert_eq!(rows[0]["state"], "open");
}

#[test]
fn the_shadow_submits_nothing_and_says_what_it_would_do() {
    let dir = tempfile::tempdir().unwrap();
    let keeper = Fake::with(&[(FULL, claimed(ME, 4, 0))]);
    let rows = step(
        &keeper,
        dir.path(),
        &[pull(1950, HEAD, &[&format!("Plan-Item: {FULL}")])],
        false,
    );
    assert!(keeper.calls().is_empty());
    assert_eq!(rows[0]["result"], "would-submit");
}

#[test]
fn an_evidence_the_keeper_refuses_leaves_no_receipt_and_is_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut keeper = Fake::with(&[(FULL, claimed(ME, 4, 0))]);
    keeper.evidence_fails = true;
    let pulls = [pull(1950, HEAD, &[&format!("Plan-Item: {FULL}")])];
    let rows = step(&keeper, dir.path(), &pulls, true);
    assert_eq!(rows[0]["result"], "error");
    keeper.evidence_fails = false;
    step(&keeper, dir.path(), &pulls, true);
    assert_eq!(keeper.calls().len(), 2);
}

#[test]
fn a_key_named_in_full_and_as_a_part_is_not_submitted() {
    let dir = tempfile::tempdir().unwrap();
    let keeper = Fake::with(&[(FULL, claimed(ME, 4, 0))]);
    let both = [
        format!("Plan-Item: {FULL}"),
        format!("Plan-Item-Part: {FULL}"),
    ];
    let both: Vec<&str> = both.iter().map(String::as_str).collect();
    assert!(step(&keeper, dir.path(), &[pull(1950, HEAD, &both)], true).is_empty());
    assert!(keeper.calls().is_empty());
}
