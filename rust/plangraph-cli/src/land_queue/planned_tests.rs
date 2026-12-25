//! A gate path also counts when the vote says it is the planned addition of an item older than
//! the work.
use super::tests::fixture::{refusals, Fixture, ITEM};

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
        ("no path", "PLANNED-ADDITION: plangraph:DEMO-ITEM", Some(0)),
    ] {
        assert_eq!(judged(&GATE, lines, created), ["gate-sentence"], "{case}");
    }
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
