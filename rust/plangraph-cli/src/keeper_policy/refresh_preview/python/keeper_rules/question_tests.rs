//! A new question or operator task must be one the owner can decide.
use super::super::batch::{invoke, method};
use super::fixture::Fixture;
use super::{MethodDef, Object, Raw};
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, interpreter_with,
};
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
        .call(
            "create_items",
            "router",
            &[json!([referring("Q", "decision:D-1")])],
        )
        .unwrap();
    let ctx = fixture.store.attr("ctx").unwrap();
    ctx.set("decisions", &rename_on_lookup(&fixture)).unwrap();
    // A priority edit reads no reference, in a batch too.
    let priority = json!([{"op":"edit","key":"demo:Q","fields":{"priority":3}}]);
    fixture.call("apply_ops", "router", &[priority]).unwrap();
    assert_ne!(fixture.show("demo:Q")["title"], "Other?");
    // The edit also drops the `Live:` line: the other writer is reported before that.
    let incomplete = referring("Q", "D-1")["description"]
        .as_str()
        .unwrap()
        .replace("\nLive: no", "");
    let fields = json!({ "description": incomplete });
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

/// A `git` that cannot list or verify a ref, and waits on the remote longer than any request.
fn failing_git(child: &mut std::process::Command) -> tempfile::TempDir {
    let path = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .unwrap();
    let bin = tempfile::tempdir().unwrap();
    let script = format!(
        "#!/bin/sh\ncase \"$3\" in\nfor-each-ref|rev-parse) exit 1;;\nls-remote) exec sleep 30;;\nesac\nexec '{}' \"$@\"\n",
        real.display()
    );
    let git = bin.path().join("git");
    pg_worker_core::executable_test_support::write_executable(&git, script);
    let dirs = std::iter::once(bin.path().to_owned()).chain(std::env::split_paths(&path));
    child.env("PATH", std::env::join_paths(dirs).unwrap());
    bin
}

#[test]
fn a_git_that_fails_or_hangs_opens_nothing_and_says_so() {
    let Some(py) = interpreter_with(
        module_path!(),
        "a_git_that_fails_or_hangs_opens_nothing_and_says_so",
        failing_git,
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let repo = repository(&fixture);
    configure_git(&fixture, &repo);
    // The local branch holds the file, but whether origin's does is not known.
    let item = referring("Q", "doc:docs/lamps.md");
    let message = fixture
        .call("create_items", "router", &[json!([item])])
        .unwrap_err();
    assert!(message.contains("reference:"), "{message}");
    // A batch reads before it writes; the writer still learns that the time ran out.
    let batch = json!([{"op":"create","item":referring("P", "pr:7")}]);
    let message = fixture.call("apply_ops", "router", &[batch]).unwrap_err();
    assert!(message.contains("ran out of time"), "{message}");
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
