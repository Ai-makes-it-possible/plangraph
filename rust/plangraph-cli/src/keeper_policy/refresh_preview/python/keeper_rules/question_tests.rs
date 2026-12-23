//! A new question or operator task must be one the owner can decide.
use super::super::batch::{invoke, method};
use super::fixture::Fixture;
use super::{MethodDef, Object, Raw};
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
    let yes = py.module("builtins").unwrap().attr("True").unwrap();
    let checked = fixture
        .store
        .attr("create_items")
        .unwrap()
        .call_with_keywords_preserving(
            &[&fixture.principal("router"), &py.json(&bare).unwrap()],
            &[("check", &yes)],
        )
        .unwrap();
    assert!(checked.is_none());
    assert!(py.exception_summary().unwrap().starts_with("validation"));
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
    configure_git(&fixture, &repo);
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

/// Run git in `repo` with a committer of its own.
fn git(repo: &str, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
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
}

/// A repository with one document and, on its remote, one pull request head.
fn repository(fixture: &Fixture<'_>) -> String {
    let repo = fixture.root.path().join("repo");
    let origin = fixture.root.path().join("origin.git");
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    std::fs::write(repo.join("docs/lamps.md"), "Lamps.\n").unwrap();
    let dir = repo.to_str().unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", "lamps"]);
    git(dir, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    git(dir, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(
        dir,
        &["push", "-q", "origin", "main:main", "main:refs/pull/7/head"],
    );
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

/// A question whose `Ref:` line is `reference`.
fn referring(id: &str, reference: &str) -> Value {
    let mut item = complete(id);
    item["description"] = json!(format!(
        "Why: ask.\nHow: pick.\n\nDecision parts:\nRef: {reference}\nNo default: The lamps stay dark until you choose.\nLive: no"
    ));
    item
}

#[test]
fn a_dangling_choices_ref_is_not_rescued_by_a_ref_line() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_dangling_choices_ref_is_not_rescued_by_a_ref_line",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let mut item = referring("Q", "decision:D-1");
    item["choices"]["refs"] = json!(["decision:D-99"]);
    let message = fixture
        .call("create_items", "router", &[json!([item])])
        .unwrap_err();
    assert!(message.contains("reference:"), "{message}");
}

#[test]
fn a_document_removed_from_the_remote_branch_opens_nothing() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_document_removed_from_the_remote_branch_opens_nothing",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let repo = repository(&fixture);
    configure_git(&fixture, &repo);
    git(&repo, &["rm", "-q", "docs/lamps.md"]);
    git(&repo, &["commit", "-qm", "removed"]);
    git(&repo, &["push", "-q", "origin", "main:main"]);
    // The clone's own branch lags behind and still holds the file.
    git(&repo, &["reset", "-q", "--hard", "HEAD~1"]);
    let item = referring("Q", "doc:docs/lamps.md");
    let message = fixture
        .call("create_items", "router", &[json!([item])])
        .unwrap_err();
    assert!(message.contains("reference:"), "{message}");
}

static RENAME: MethodDef = method(c"test_rename_during_lookup", rename);

/// Stand in for the decisions log: while it is read, another writer retitles the question.
unsafe extern "C" fn rename(conn: Raw, _: Raw) -> Raw {
    invoke(conn, std::ptr::null_mut(), |py, conn, _| {
        let update = py.text("UPDATE items SET title='Other?' WHERE key='demo:Q'")?;
        conn.method("execute", &[&update])?;
        py.module("builtins")?.attr("True").map(Some)
    })
}

/// Replace the decisions log by one that changes `demo:Q` when it is asked.
fn rename_on_lookup<'py>(fixture: &Fixture<'py>) -> Object<'py> {
    let py = fixture.py;
    let adapter = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[])
        .unwrap();
    let has = py.scoped_callable(&RENAME, &fixture.conn).unwrap();
    adapter.set("has", &has).unwrap();
    adapter
}

#[test]
fn an_edit_is_refused_when_the_question_changed_during_the_lookup() {
    let Some(py) = interpreter_for(
        module_path!(),
        "an_edit_is_refused_when_the_question_changed_during_the_lookup",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    fixture
        .call("create_items", "router", &[json!([complete("Q")])])
        .unwrap();
    let ctx = fixture.store.attr("ctx").unwrap();
    ctx.set("decisions", &rename_on_lookup(&fixture)).unwrap();
    // A priority edit reads no reference, in a batch too.
    let priority = json!([{"op":"edit","key":"demo:Q","fields":{"priority":3}}]);
    fixture.call("apply_ops", "router", &[priority]).unwrap();
    assert_ne!(fixture.show("demo:Q")["title"], "Other?");
    let fields = json!({"description": referring("Q", "decision:D-1")["description"]});
    let message = fixture
        .call("edit_definition", "router", &[json!("demo:Q"), fields])
        .unwrap_err();
    assert!(message.starts_with("conflict"), "{message}");
}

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

/// Point the Store at `repo` for every project.
fn configure_git(fixture: &Fixture<'_>, repo: &str) {
    let py = fixture.py;
    let git = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[])
        .unwrap();
    for (name, value) in [("repo_path", repo), ("repo_ref", "main")] {
        git.set(name, &py.select_page(&py.text(value).unwrap()).unwrap())
            .unwrap();
    }
    fixture.store.attr("ctx").unwrap().set("git", &git).unwrap();
}
