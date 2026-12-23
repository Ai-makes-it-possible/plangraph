//! A new question or operator task must be one the owner can decide.
use super::fixture::Fixture;
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
use serde_json::{json, Value};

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
    let checked = fixture
        .store
        .attr("create_items")
        .unwrap()
        .call_preserving_error(
            &[&fixture.principal("router"), &py.json(&bare).unwrap()],
            || Ok(()),
        )
        .unwrap();
    assert!(checked.is_none());
    py.clear_exception();
    assert!(fixture.call("show", "router", &[json!("demo:Q")]).is_err());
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
fn a_reference_must_open_and_a_live_reading_must_be_fresh() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_reference_must_open_and_a_live_reading_must_be_fresh",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let repo = repository(&fixture);
    let git = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[])
        .unwrap();
    for (name, value) in [("repo_path", repo.as_str()), ("repo_ref", "main")] {
        git.set(name, &py.select_page(&py.text(value).unwrap()).unwrap())
            .unwrap();
    }
    fixture.store.attr("ctx").unwrap().set("git", &git).unwrap();
    let ask = |id: &str, reference: &str, live: &str| {
        let mut item = complete(id);
        item["description"] = json!(format!(
            "Why: ask.\nHow: pick.\n\nDecision parts:\nRef: {reference}\nNo default: The lamps stay dark until you choose.\n{live}"
        ));
        fixture.call("create_items", "router", &[json!([item])])
    };
    for (id, reference) in [
        ("I", "item:demo:MISSING"),
        ("D", "decision:D-99"),
        ("F", "doc:docs/absent.md"),
        ("P", "pr:999"),
        ("X", "a note on the desk"),
    ] {
        let message = ask(id, reference, "Live: no").unwrap_err();
        assert!(message.contains("reference:"), "{reference}: {message}");
    }
    for (id, reference) in [
        ("I2", "item:LAMPS"),
        ("D2", "D-1"),
        ("F2", "doc:docs/lamps.md"),
        ("P2", "#7"),
    ] {
        ask(id, reference, "Live: no").unwrap_or_else(|error| panic!("{reference}: {error}"));
    }
    let old = (chrono::Utc::now() - chrono::Duration::hours(25)).to_rfc3339();
    let fresh = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
    for live in [
        format!("Live: read {old} the lamp log"),
        "Live: read today".into(),
    ] {
        let message = ask("OLD", "item:LAMPS", &live).unwrap_err();
        assert!(message.contains("live:"), "{message}");
    }
    ask(
        "NEW",
        "item:LAMPS",
        &format!("Live: read {fresh} the lamp log"),
    )
    .unwrap();
}

/// A repository with one document and, on its remote, one pull request head.
fn repository(fixture: &Fixture<'_>) -> String {
    let repo = fixture.root.path().join("repo");
    let origin = fixture.root.path().join("origin.git");
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    std::fs::write(repo.join("docs/lamps.md"), "Lamps.\n").unwrap();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args([
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "lamps"]);
    git(&["init", "-q", "--bare", origin.to_str().unwrap()]);
    git(&["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&["push", "-q", "origin", "main:main", "main:refs/pull/7/head"]);
    repo.to_str().unwrap().to_owned()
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
