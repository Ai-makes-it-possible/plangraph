//! A new question or operator task must be one the owner can decide.
use super::fixture::Fixture;
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
use serde_json::{json, Value};

#[path = "question_batch_tests.rs"]
mod batch;
#[path = "question_reference_tests.rs"]
mod references;

/// A complete question in the shape the batches use.
fn complete(id: &str) -> Value {
    json!({
        "project":"demo", "id":id, "kind":"question", "under":"GOAL",
        "operator":true, "wait":"answer", "title":"Which colour do the lamps get?",
        "description":"Why: the board asks.\nHow: the owner picks.\n\nDecision parts:\nRef: item:demo:LAMPS\nNo default: The lamps stay dark until you choose.\nLive: no",
        "choices":{
            "options":[
                {"id":"red","label":"Red","consequence":"Ships can see them."},
                {"id":"green","label":"Green","consequence":"The board is happy."}
            ],
            "default":null,
            "blocks":"demo:LAMPS"
        }
    })
}

#[test]
fn every_way_in_refuses_a_question_without_its_parts() {
    let Some(py) = interpreter_for(
        module_path!(),
        "every_way_in_refuses_a_question_without_its_parts",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let bare =
        json!([{"project":"demo","id":"Q","kind":"question","under":"GOAL","title":"Colour?"}]);
    let task =
        json!([{"project":"demo","id":"T","kind":"operator_task","under":"GOAL","title":"Paint"}]);
    let batch = json!([{"op":"create","item":bare[0]}]);
    for refusal in [
        fixture.call("create_items", "router", std::slice::from_ref(&bare)),
        fixture.call("create_items", "lead", &[task]),
        fixture.call("apply_ops", "router", &[batch]),
    ] {
        let message = refusal.unwrap_err();
        for part in [
            "options:",
            "default:",
            "blocks:",
            "reference:",
            "live:",
            "Example:",
        ] {
            assert!(message.contains(part), "{part} not in {message}");
        }
    }
    // The Store's own checks would pass this row, so only the question rule can refuse it.
    let mut explained = bare.clone();
    explained[0]["description"] = json!("Why: ask.\nHow: pick.");
    let yes = py.module("builtins").unwrap().attr("True").unwrap();
    let checked = fixture
        .store
        .attr("create_items")
        .unwrap()
        .call_with_keywords_preserving(
            &[&fixture.principal("router"), &py.json(&explained).unwrap()],
            &[("check", &yes)],
        )
        .unwrap();
    assert!(checked.is_none());
    let preview = py.exception_summary().unwrap();
    assert!(preview.starts_with("validation"), "{preview}");
    assert!(preview.contains("options:"), "{preview}");
    // One unknown value does not hide the other missing parts.
    let unknown = json!([{"project":"demo","id":"U","kind":"question","under":"GOAL",
        "title":"Colour?","choices":{"default":"maybe"}}]);
    let message = fixture
        .call("create_items", "router", &[unknown])
        .unwrap_err();
    for part in ["demo:U:", "default:", "reference:", "live:", "Example:"] {
        assert!(message.contains(part), "{part} not in {message}");
    }
    // A refusal names the option by its place: the id is the caller's own text.
    let mut silent = complete("SILENT");
    silent["choices"]["options"][1] = json!({"id":"zz-marker","label":"Green"});
    let message = fixture
        .call("create_items", "router", &[json!([silent])])
        .unwrap_err();
    assert!(message.contains("option 2 does not say"), "{message}");
    assert!(!message.contains("zz-marker"), "{message}");
    assert!(fixture.call("show", "router", &[json!("demo:Q")]).is_err());
}

#[test]
fn a_rejected_name_is_neither_said_nor_audited() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_rejected_name_is_neither_said_nor_audited",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    // What someone pasted into the wrong field, as an id and as a project.
    for (who, project, id) in [
        ("router", "demo", "user:zz-marker"),
        ("lead", "zz marker", "Q"),
    ] {
        let row = json!({"project":project,"id":id,"kind":"question","under":"demo:GOAL",
            "title":"Colour?"});
        let message = fixture
            .call("create_items", who, &[json!([row])])
            .unwrap_err();
        assert!(message.contains("must match"), "{message}");
        assert!(!message.contains("marker"), "{message}");
        // A batch names its operation by the Store's own label; the question rule adds nothing.
        let batch = json!([{"op":"create","item":row}]);
        let message = fixture.call("apply_ops", "router", &[batch]).unwrap_err();
        assert!(message.contains("must match"), "{message}");
        assert!(!message.contains("owner cannot decide"), "{message}");
    }
    let audited = fixture.text_of(
        "SELECT CAST(COUNT(*) AS TEXT) FROM audit_log WHERE action='create_items' \
         AND msg LIKE '%marker%'",
    );
    assert_eq!(audited, "0");
}

#[test]
fn a_name_too_long_for_a_key_is_named_by_its_row() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_name_too_long_for_a_key_is_named_by_its_row",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let row = |project: &str, id: &str| json!({"project":project,"id":id,"kind":"question","under":"demo:GOAL","title":"Colour?"});
    // An id over 180 characters, then a full key over 200 made of two shorter names.
    for (project, id) in [
        ("demo".to_owned(), "z".repeat(181)),
        ("z".repeat(100), "z".repeat(100)),
    ] {
        let rows = json!([complete("FINE"), row(&project, &id)]);
        let message = fixture.call("create_items", "router", &[rows]).unwrap_err();
        assert!(message.contains("item 2"), "{message}");
        assert!(message.contains("options:"), "{message}");
        assert!(!message.contains(&"z".repeat(100)), "{message}");
    }
    let audited = fixture.text_of(&format!(
        "SELECT CAST(COUNT(*) AS TEXT) FROM audit_log WHERE msg LIKE '%{}%'",
        "z".repeat(100)
    ));
    assert_eq!(audited, "0");
    // The longest id a key may hold is still said.
    let id = "z".repeat(180);
    let message = fixture
        .call("create_items", "router", &[json!([row("demo", &id)])])
        .unwrap_err();
    assert!(message.contains(&format!("demo:{id}")), "{message}");
}

#[test]
fn a_complete_question_reads_back_unchanged_on_each_way_in() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_complete_question_reads_back_unchanged_on_each_way_in",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let mut referenced = complete("REFS");
    referenced["description"] = json!("Why: ask.\nHow: pick.\n\nDecision parts:\nNo default: The lamps stay dark until you choose.\nLive: no");
    referenced["choices"]["refs"] = json!(["decision:D-1"]);
    referenced["choices"]["default"] = json!("red");
    fixture
        .call("create_items", "lead", &[json!([complete("Q")])])
        .unwrap();
    fixture
        .call(
            "apply_ops",
            "router",
            &[json!([{"op":"create","item":referenced},{"op":"create","item":complete("TODAY")}])],
        )
        .unwrap();
    for (key, sent) in [
        ("demo:Q", complete("Q")),
        ("demo:REFS", referenced),
        ("demo:TODAY", complete("TODAY")),
    ] {
        let shown = fixture.show(key);
        assert_eq!(shown["description"], sent["description"]);
        assert_eq!(shown["choices"]["options"], sent["choices"]["options"]);
        assert_eq!(shown["choices"]["default"], sent["choices"]["default"]);
        assert_eq!(shown["choices"]["blocks"], sent["choices"]["blocks"]);
        assert_eq!(shown["choices"]["refs"], sent["choices"]["refs"]);
    }
}

#[test]
fn old_questions_stay_until_their_text_is_edited() {
    let Some(py) = interpreter_for(
        module_path!(),
        "old_questions_stay_until_their_text_is_edited",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    let old = json!({"project":"demo","id":"OLD","kind":"question","under":"GOAL",
        "title":"Colour?","description":"Why: old.\nHow: ask."});
    fixture
        .call("create_items", "router", &[json!([old])])
        .unwrap();
    fixture.bind();
    assert_eq!(fixture.show("demo:OLD")["title"], "Colour?");
    fixture
        .call("set_priority", "router", &[json!("demo:OLD"), json!(5)])
        .unwrap();
    fixture
        .call(
            "edit_definition",
            "router",
            &[json!("demo:OLD"), json!({"priority":6})],
        )
        .unwrap();
    for fields in [
        json!({"title":"Which colour?"}),
        json!({"description":"Why: new.\nHow: ask."}),
    ] {
        let message = fixture
            .call(
                "edit_definition",
                "router",
                &[json!("demo:OLD"), fields.clone()],
            )
            .unwrap_err();
        assert!(message.contains("options:"), "{message}");
        let batch = json!([{"op":"edit","key":"demo:OLD","fields":fields}]);
        assert!(fixture.call("apply_ops", "router", &[batch]).is_err());
    }
    let filled = complete("OLD");
    let fields = json!({"title":filled["title"],"description":filled["description"],
        "choices":filled["choices"]});
    fixture
        .call("edit_definition", "router", &[json!("demo:OLD"), fields])
        .unwrap();
    assert_eq!(fixture.show("demo:OLD")["title"], filled["title"]);
}

#[test]
fn the_word_none_is_no_default_and_needs_no_options() {
    let Some(py) = interpreter_for(
        module_path!(),
        "the_word_none_is_no_default_and_needs_no_options",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let mut item = complete("NONE");
    item["choices"]["default"] = json!("none");
    fixture
        .call("create_items", "router", &[json!([item])])
        .unwrap();
    assert_eq!(fixture.show("demo:NONE")["choices"]["default"], Value::Null);
    let record = json!([{"project":"demo","id":"D","kind":"decision","under":"GOAL",
        "title":"Colour","description":"Why: ask.\nHow: record it.",
        "choices":{"default":"none"}}]);
    fixture.call("create_items", "router", &[record]).unwrap();
    assert_eq!(fixture.show("demo:D")["choices"]["default"], Value::Null);
}
