//! A gate path also counts when the vote says it is the planned addition of an item older than
//! the work.
use super::{
    keeper_items,
    tests::fixture::{refusals, Fixture, ITEM},
};
use crate::feeder::Transport;
use serde_json::{json, Value};
use std::cell::RefCell;

/// A Keeper that answers one snapshot and keeps what was asked.
#[derive(Default)]
struct Snapshot(RefCell<Vec<String>>);

impl Transport for Snapshot {
    fn call(&self, verb: &str, _: Option<Value>) -> Result<Value, String> {
        self.0.borrow_mut().push(verb.to_owned());
        // The Keeper writes a time in whole seconds with `Z`.
        Ok(json!({"items": [
            {"key": ITEM, "state": "open", "created_at": "2026-12-25T08:00:00Z"},
            {"key": "plangraph:UNDATED", "state": "open", "created_at": null},
        ]}))
    }
}

#[test]
fn the_keeper_snapshot_gives_when_each_item_was_made() {
    let keeper = Snapshot::default();
    let items = keeper_items(&keeper).unwrap();
    assert_eq!(
        *keeper.0.borrow(),
        ["snapshot?fmt=json&fields=state,created_at&blocks=items"]
    );
    assert_eq!(items[ITEM], Some(1_798_185_600));
    assert_eq!(items["plangraph:UNDATED"], None);
}

/// Pull request 1 writes `files`; its one vote carries `lines`.
fn judged(files: &[(&str, &str)], lines: &str, created: Option<i64>) -> Vec<String> {
    let mut fixture = Fixture::new();
    fixture.item_created = created;
    let head = fixture.pull(1, files);
    fixture.review(&head, "openai", &format!("{lines}\nVERDICT: PASS\n"));
    let record = fixture.run(true).unwrap();
    refusals(&record, 1)
}

const GATE: [(&str, &str); 1] = [("deploy/unit.service", "[Service]\nNice=1\n")];

#[test]
fn a_planned_addition_of_an_older_item_covers_its_gate_paths() {
    let planned = format!("PLANNED-ADDITION: {ITEM} deploy/unit.service");
    assert!(judged(&GATE, &planned, Some(0)).is_empty());
    for (case, lines, created) in [
        ("younger than the work", planned.as_str(), Some(i64::MAX)),
        ("creation unknown", planned.as_str(), None),
        (
            "another item",
            "PLANNED-ADDITION: plangraph:OTHER deploy/unit.service",
            Some(0),
        ),
    ] {
        assert_eq!(judged(&GATE, lines, created), ["gate-sentence"], "{case}");
    }
    assert_eq!(
        judged(&GATE, "PLANNED-ADDITION: plangraph:DEMO-ITEM", Some(0)),
        ["no-vote", "gate-sentence"]
    );
}

#[test]
fn a_removed_test_is_no_planned_addition() {
    let files = [(
        "rust/demo/src/lib.rs",
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn keeps() {}\n}\n",
    )];
    let planned = format!("PLANNED-ADDITION: {ITEM} tests::also rust/demo/src/lib.rs::tests::also");
    assert_eq!(judged(&files, &planned, Some(0)), ["gate-sentence"]);
    let both =
        format!("PLANNED-ADDITION: {ITEM} deploy/unit.service\nNO-CHECK-WEAKENED: tests::also");
    let mixed = [files[0], GATE[0]];
    assert!(judged(&mixed, &both, Some(0)).is_empty());
}
