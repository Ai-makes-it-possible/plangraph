//! Batch question checks at the Store entry point.
use super::references::{configure_git, referring, repository};
use super::{complete, Fixture};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
use serde_json::json;

#[test]
fn a_batch_edits_a_question_it_has_just_created() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_batch_edits_a_question_it_has_just_created",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let repo = repository(&fixture);
    configure_git(&fixture, &repo);
    let fields = json!({"description": referring("Q", "doc:docs/lamps.md")["description"]});
    let batch = json!([{"op":"create","item":complete("Q")},
        {"op":"edit","key":"demo:Q","fields":fields}]);
    fixture.call("apply_ops", "router", &[batch]).unwrap();
    assert_eq!(fixture.show("demo:Q")["description"], fields["description"]);
}

#[test]
fn a_batch_reads_the_references_of_the_rows_as_it_leaves_them() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_batch_reads_the_references_of_the_rows_as_it_leaves_them",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let repo = repository(&fixture);
    configure_git(&fixture, &repo);
    let lane = json!({"project":"demo","id":"L","under":"GOAL","title":"Paint",
        "done_criteria":"Painted.","description":"Why: dark.\nHow: paint."});
    fixture
        .call("create_items", "router", &[json!([lane, complete("Q")])])
        .unwrap();
    let asked = referring("L", "doc:docs/lamps.md");
    let turned = json!([{"op":"set_kind","key":"demo:L","kind":"question"},
        {"op":"edit","key":"demo:L",
         "fields":{"description":asked["description"],"choices":asked["choices"]}}]);
    fixture.call("apply_ops", "router", &[turned]).unwrap();
    assert_eq!(fixture.show("demo:L")["description"], asked["description"]);
    // An unqualified pull request is the one of the project the question has moved to.
    let fields = json!({"description": referring("Q", "#7")["description"]});
    let moved = json!([{"op":"rehome","key":"demo:Q","new_project":"else"},
        {"op":"edit","key":"demo:Q","fields":fields}]);
    fixture.call("apply_ops", "router", &[moved]).unwrap();
    assert_eq!(fixture.show("else:Q")["description"], fields["description"]);
}

#[test]
fn a_batch_keeps_a_question_where_it_is_when_its_new_key_is_taken() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_batch_keeps_a_question_where_it_is_when_its_new_key_is_taken",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let repo = repository(&fixture);
    configure_git(&fixture, &repo);
    fixture
        .call("create_items", "router", &[json!([complete("Q")])])
        .unwrap();
    let mut other = complete("Q");
    other["project"] = json!("else");
    other["under"] = json!("demo:GOAL");
    let fields = json!({"description": referring("Q", "#7")["description"]});
    let moved = [
        json!({"op":"rehome","key":"demo:Q","new_project":"else"}),
        json!({"op":"edit","key":"demo:Q","fields":fields}),
    ];
    // The key is taken first by a row of the same batch, then by a stored item.
    for create_first in [true, false] {
        let mut ops = moved.to_vec();
        if create_first {
            ops.insert(0, json!({"op":"create","item":other}));
        } else {
            fixture
                .call("create_items", "router", &[json!([other])])
                .unwrap();
        }
        let message = fixture
            .call("apply_ops", "router", &[json!(ops)])
            .unwrap_err();
        assert!(message.contains("else:Q already exists"), "{message}");
        assert!(!message.contains("reference:"), "{message}");
    }
}

/// A create that only provisionally occupies a destination must not hide its pull request.
#[test]
fn refused_create_does_not_poison_a_later_rehomed_question() {
    let Some(py) = interpreter_for(
        module_path!(),
        "refused_create_does_not_poison_a_later_rehomed_question",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let repo = repository(&fixture);
    configure_git(&fixture, &repo);
    let git = fixture.store.attr("ctx").unwrap().attr("git").unwrap();
    let configure_project = |project: &str| {
        let paths = py.json(&json!({(project):repo})).unwrap();
        git.set("repo_path", &paths.attr("get").unwrap()).unwrap();
    };
    configure_project("else");
    fixture
        .call("create_items", "router", &[json!([complete("Q")])])
        .unwrap();
    let mut incoming = complete("Q");
    incoming["project"] = json!("else");
    incoming["under"] = json!("demo:GOAL");
    let mut refused = incoming.clone();
    refused["priority"] = json!(-1);
    let rehome = json!({"op":"rehome","key":"demo:Q","new_project":"else"});
    let edit = |reference: &str| {
        json!({"op":"edit","key":"demo:Q",
               "fields":{"description":referring("Q", reference)["description"]}})
    };

    // The Store evaluates later ops under savepoints and reports all refusals.
    // The batch remains atomic even when the rehome and edit themselves pass.
    for project in ["else", "last"] {
        configure_project(project);
        let mut ops = vec![json!({"op":"create","item":refused}), rehome.clone()];
        if project == "last" {
            ops.push(json!({"op":"rehome","key":"else:Q","new_project":"last"}));
        }
        ops.push(edit("#7"));
        let message = fixture
            .call("apply_ops", "router", &[json!(ops)])
            .unwrap_err();
        assert_eq!(
            message,
            "validation: op 1 create else:Q: validation priority must be between 0 and 10"
        );
        assert_eq!(
            fixture.show("demo:Q")["description"],
            complete("Q")["description"]
        );
        assert!(fixture.call("show", "router", &[json!("else:Q")]).is_err());
        assert!(fixture.call("show", "router", &[json!("last:Q")]).is_err());
    }
    configure_project("else");

    let ops = json!([{"op":"create","item":incoming}, rehome, edit("#7")]);
    let message = fixture.call("apply_ops", "router", &[ops]).unwrap_err();
    assert!(!message.contains("op 1 create"), "{message}");
    assert!(
        message.contains("op 2 rehome demo:Q: conflict else:Q already exists"),
        "{message}"
    );
    assert!(message.contains("op 3 edit demo:Q"), "{message}");
    assert!(
        message.contains("demo:Q: the owner cannot decide"),
        "{message}"
    );
    assert!(message.contains("reference:"), "{message}");

    let ops = json!([rehome, edit("#999")]);
    let message = fixture.call("apply_ops", "router", &[ops]).unwrap_err();
    assert!(message.contains("op 2 edit demo:Q"), "{message}");
    assert!(
        message.contains("else:Q: the owner cannot decide"),
        "{message}"
    );
    assert!(message.contains("reference:"), "{message}");

    fixture
        .call("apply_ops", "router", &[json!([rehome, edit("#7")])])
        .unwrap();
    assert_eq!(
        fixture.show("else:Q")["description"],
        referring("Q", "#7")["description"]
    );
}
