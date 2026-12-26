//! A note edit on a real Store: refused, replaced, appended and shown.
use super::super::batch::{invoke, method};
use super::fixture::Fixture;
use super::{note, MethodDef, Object, Raw};
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, start_daemon_without_serving,
};
use serde_json::{json, Value};

const KEY: &str = "demo:LAMPS";

fn bound<'py>(py: &'py super::Python) -> Fixture<'py> {
    let fixture = Fixture::bound(py);
    note::install(py).unwrap();
    fixture
}

fn edit(fixture: &Fixture, fields: Value) -> Result<Value, String> {
    fixture.call("edit_definition", "router", &[json!(KEY), fields])
}

fn note_of(fixture: &Fixture) -> Value {
    fixture.show(KEY)["note"].clone()
}

fn events(fixture: &Fixture) -> String {
    fixture.text_of("SELECT CAST(COUNT(*) AS TEXT) FROM events")
}

#[test]
fn an_edit_that_drops_a_line_is_refused_and_changes_nothing() {
    let Some(py) = interpreter_for(
        module_path!(),
        "an_edit_that_drops_a_line_is_refused_and_changes_nothing",
    ) else {
        return;
    };
    let fixture = bound(&py);
    edit(&fixture, json!({"note":"kept line\nhidden line"})).unwrap();
    let before = events(&fixture);

    let refused = edit(&fixture, json!({"note":"kept line\nother", "title":"New"})).unwrap_err();
    assert!(
        refused.starts_with("note_would_be_replaced: this edit drops 1 stored note line(s)"),
        "{refused}"
    );
    assert!(!refused.contains("hidden"), "{refused}");
    let refused = edit(&fixture, json!({"note":null})).unwrap_err();
    assert!(refused.contains("drops 2 "), "{refused}");
    assert_eq!(events(&fixture), before);
    assert_eq!(note_of(&fixture), "kept line\nhidden line");
    assert_eq!(fixture.show(KEY)["title"], "Lamps");

    // Adding lines around the stored ones drops none.
    edit(&fixture, json!({"note":"first\nhidden line\nkept line"})).unwrap();
}

#[test]
fn only_a_true_replace_note_replaces() {
    let Some(py) = interpreter_for(module_path!(), "only_a_true_replace_note_replaces") else {
        return;
    };
    let fixture = bound(&py);
    edit(&fixture, json!({"note":"old"})).unwrap();
    for (fields, cause) in [
        (
            json!({"note":"new", "replace_note":false}),
            "note_would_be_replaced:",
        ),
        (json!({"note":"new", "replace_note":"true"}), "validation:"),
        (json!({"note":"new", "replace_note":1}), "validation:"),
        (json!({"replace_note":true}), "validation:"),
    ] {
        let refused = edit(&fixture, fields).unwrap_err();
        assert!(refused.starts_with(cause), "{cause} {refused}");
        assert_eq!(note_of(&fixture), "old");
    }
    edit(&fixture, json!({"note":"new", "replace_note":true})).unwrap();
    assert_eq!(note_of(&fixture), "new");
    // The permission ends with its own edit.
    let refused = edit(&fixture, json!({"note":"later"})).unwrap_err();
    assert!(refused.starts_with("note_would_be_replaced:"), "{refused}");
}

#[test]
fn an_append_keeps_the_stored_text_byte_for_byte() {
    let Some(py) = interpreter_for(
        module_path!(),
        "an_append_keeps_the_stored_text_byte_for_byte",
    ) else {
        return;
    };
    let fixture = bound(&py);
    edit(&fixture, json!({"append_note":"a\r\n\r\nb"})).unwrap();
    assert_eq!(note_of(&fixture), "a\r\n\r\nb");
    edit(&fixture, json!({"append_note":"c\n"})).unwrap();
    edit(&fixture, json!({"append_note":"d"})).unwrap();
    assert_eq!(note_of(&fixture), "a\r\n\r\nb\nc\nd");
    for fields in [
        json!({"append_note":""}),
        json!({"append_note":7}),
        json!({"append_note":"e", "note":"e"}),
        json!({"append_note":"e", "replace_note":true}),
    ] {
        let refused = edit(&fixture, fields).unwrap_err();
        assert!(refused.starts_with("validation:"), "{refused}");
    }
    assert_eq!(note_of(&fixture), "a\r\n\r\nb\nc\nd");
}

static RACE: MethodDef = method(c"fixture_note_race", race);

/// Another writer commits a note after the edit read the item and before it takes the lock.
unsafe extern "C" fn race(state: Raw, args: Raw) -> Raw {
    invoke(state, args, |py, state, _| {
        let conn = state.method("__getitem__", &[&py.int(1)?])?;
        let sql = py.text("UPDATE items SET note='theirs' WHERE key='demo:LAMPS'")?;
        conn.method("execute", &[&sql])?;
        let store = state.method("__getitem__", &[&py.int(2)?])?;
        store.attr("_item_cache")?.method("bump", &[])?;
        let original = state.method("__getitem__", &[&py.int(0)?])?;
        original.forward_preserving_error(&py.arguments(&[])?, || Ok(()))
    })
}

#[test]
fn an_append_that_meets_a_concurrent_note_conflicts() {
    let Some(py) = interpreter_for(
        module_path!(),
        "an_append_that_meets_a_concurrent_note_conflicts",
    ) else {
        return;
    };
    let fixture = bound(&py);
    edit(&fixture, json!({"note":"mine"})).unwrap();
    let state = py.module("builtins").unwrap().attr("list").unwrap();
    let state = state.call(&[], &[]).unwrap();
    let original = fixture.store.attr("_all_items").unwrap();
    for value in [&original, &fixture.conn, &fixture.store] {
        state.method("append", &[value]).unwrap();
    }
    let racing: Object<'_> = py.scoped_callable(&RACE, &state).unwrap();
    fixture.store.set("_all_items", &racing).unwrap();

    let refused = edit(&fixture, json!({"append_note":"more"})).unwrap_err();
    assert!(refused.starts_with("conflict:"), "{refused}");
    fixture.store.set("_all_items", &original).unwrap();
    assert_eq!(note_of(&fixture), "theirs");
}

#[test]
fn a_batch_edit_is_held_to_the_same_rule_and_stays_atomic() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_batch_edit_is_held_to_the_same_rule_and_stays_atomic",
    ) else {
        return;
    };
    let fixture = bound(&py);
    edit(&fixture, json!({"note":"old"})).unwrap();
    let apply = |fields: Value| {
        let ops = json!([
            {"op":"edit", "key":KEY, "fields":{"title":"Changed first"}},
            {"op":"edit", "key":KEY, "fields":fields},
        ]);
        fixture.call("apply_ops", "router", &[ops])
    };
    let before = events(&fixture);
    let refused = apply(json!({"note":"new"})).unwrap_err();
    assert!(refused.contains("note_would_be_replaced"), "{refused}");
    assert_eq!(events(&fixture), before);
    assert_eq!(fixture.show(KEY)["title"], "Lamps");

    apply(json!({"append_note":"added"})).unwrap();
    assert_eq!(note_of(&fixture), "old\nadded");
    apply(json!({"note":"new", "replace_note":true})).unwrap();
    assert_eq!(note_of(&fixture), "new");
}

#[test]
fn show_carries_the_whole_note_and_the_text_view_its_first_line() {
    let Some(py) = interpreter_for(
        module_path!(),
        "show_carries_the_whole_note_and_the_text_view_its_first_line",
    ) else {
        return;
    };
    let fixture = bound(&py);
    assert!(fixture.show(KEY).get("note").is_none());
    edit(&fixture, json!({"note":"Lämpchen first\nsecond"})).unwrap();
    let info = fixture.show(KEY);
    assert_eq!(info["note"], "Lämpchen first\nsecond");

    py.bind_deployment().unwrap();
    let fmt = py.module("plangraph.keeper.fmt").unwrap();
    let text = fmt
        .method("show_text", &[&py.json(&info).unwrap()])
        .unwrap();
    let text = py.decode(&text).unwrap();
    assert!(text.contains("note (21 chars): Lämpchen first\n"), "{text}");
    assert!(!text.contains("second"), "{text}");
}

#[test]
fn the_daemon_start_alone_holds_a_stored_note_and_shows_it() {
    let Some(py) = interpreter_for(
        module_path!(),
        "the_daemon_start_alone_holds_a_stored_note_and_shows_it",
    ) else {
        return;
    };
    start_daemon_without_serving(&py);
    let fixture = Fixture::unbound(&py);
    edit(&fixture, json!({"note":"stored"})).unwrap();
    let refused = edit(&fixture, json!({"note":"other"})).unwrap_err();
    assert!(refused.starts_with("note_would_be_replaced:"), "{refused}");
    assert_eq!(note_of(&fixture), "stored");
}
