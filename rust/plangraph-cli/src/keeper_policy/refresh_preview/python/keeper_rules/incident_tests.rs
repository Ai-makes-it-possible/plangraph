//! A defect that returns after its item is done gets a linked item of its own.
use super::fixture::Fixture;
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
use serde_json::{json, Value};

const SOURCE: &str = "demo:SOURCE";
const CHILD: &str = "demo:SOURCE-REGRESSION-1";

/// A done lane under the goal that names a spec.
fn with_done_source(fixture: &Fixture<'_>) {
    fixture
        .call(
            "create_items",
            "router",
            &[
                json!([{"project":"demo","id":"SOURCE","under":"GOAL","title":"Ring the bell",
                "design_ref":"docs/specs/SOURCE.md","done_criteria":"The bell rings.",
                "description":"Why: silent.\nHow: ring it."}]),
            ],
        )
        .unwrap();
    fixture.sql("UPDATE items SET state='done' WHERE key='demo:SOURCE'");
}

fn report(fixture: &Fixture<'_>, who: &str, text: &str) -> Result<Value, String> {
    fixture.call("incident", who, &[json!(SOURCE), json!(text)])
}

/// The incident texts of an item, in the order they arrived.
fn incidents(fixture: &Fixture<'_>, key: &str) -> Vec<Value> {
    fixture.show(key)["incidents"]
        .as_array()
        .map(|rows| rows.iter().map(|row| row["text"].clone()).collect())
        .unwrap_or_default()
}

#[test]
fn done_incident_creates_open_linked_regression() {
    let Some(py) = interpreter_for(
        module_path!(),
        "done_incident_creates_open_linked_regression",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_done_source(&fixture);
    let before = fixture.show(SOURCE);
    let reply = report(&fixture, "lead", "The bell is silent again.").unwrap();
    assert_eq!(reply["key"], CHILD);
    assert_eq!(reply["regression_of"], SOURCE);
    let child = fixture.show(CHILD);
    assert_eq!(child["state"], "open");
    assert_eq!(child["regression_of"], SOURCE);
    assert_eq!(child["corrects"], SOURCE);
    assert_eq!(child["design_ref"], "docs/specs/SOURCE.md");
    let description = child["description"].as_str().unwrap();
    assert!(
        description.contains("Why: The bell is silent again."),
        "{description}"
    );
    let parents = fixture.show("demo:GOAL")["depends_on"].to_string();
    assert!(parents.contains(CHILD), "{parents}");
    assert_eq!(incidents(&fixture, CHILD), ["The bell is silent again."]);
    let mut after = fixture.show(SOURCE);
    assert_eq!(after["state"], "done");
    assert_eq!(after["corrected_by"], json!([CHILD]));
    // The back-link is read from the child: nothing stored on the source changed.
    after["corrected_by"] = before["corrected_by"].clone();
    assert_eq!(after, before);
}

#[test]
fn second_incident_appends_to_open_regression() {
    let Some(py) = interpreter_for(module_path!(), "second_incident_appends_to_open_regression")
    else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_done_source(&fixture);
    report(&fixture, "lead", "First report.").unwrap();
    assert_eq!(
        report(&fixture, "router", "Second report.").unwrap()["key"],
        CHILD
    );
    fixture.sql("UPDATE items SET state='claimed' WHERE key='demo:SOURCE-REGRESSION-1'");
    assert_eq!(
        report(&fixture, "lead", "Third report.").unwrap()["key"],
        CHILD
    );
    assert_eq!(
        incidents(&fixture, CHILD),
        ["First report.", "Second report.", "Third report."]
    );
    assert!(fixture
        .call("show", "router", &[json!("demo:SOURCE-REGRESSION-2")])
        .is_err());
}

#[test]
fn closed_regression_allocates_new_suffix() {
    let Some(py) = interpreter_for(module_path!(), "closed_regression_allocates_new_suffix") else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_done_source(&fixture);
    report(&fixture, "lead", "First report.").unwrap();
    fixture.sql("UPDATE items SET state='done' WHERE key='demo:SOURCE-REGRESSION-1'");
    let second = report(&fixture, "lead", "Back once more.").unwrap();
    assert_eq!(second["key"], "demo:SOURCE-REGRESSION-2");
    assert_eq!(fixture.show(CHILD)["regression_of"], SOURCE);
    assert_eq!(incidents(&fixture, CHILD), ["First report."]);
}

#[test]
fn incident_preserves_existing_refusals() {
    let Some(py) = interpreter_for(module_path!(), "incident_preserves_existing_refusals") else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_done_source(&fixture);
    fixture.sql(
        "INSERT INTO principals(name,role,projects,active) VALUES('other','l1','[\"else\"]',1)",
    );
    let refused = |who: &str, args: &[Value], code: &str| {
        let message = fixture.call("incident", who, args).unwrap_err();
        assert!(message.starts_with(code), "{who}: {message}");
    };
    refused("other", &[json!(SOURCE), json!("Not mine.")], "forbidden");
    refused("lead", &[json!(SOURCE), json!(" ")], "validation");
    refused(
        "lead",
        &[json!(SOURCE), json!("Bad link."), json!("file:///tmp/x")],
        "validation",
    );
    assert!(fixture.call("show", "router", &[json!(CHILD)]).is_err());
    fixture.sql("UPDATE items SET state='cancelled' WHERE key='demo:SOURCE'");
    refused("lead", &[json!(SOURCE), json!("Too late.")], "bad_state");
}
