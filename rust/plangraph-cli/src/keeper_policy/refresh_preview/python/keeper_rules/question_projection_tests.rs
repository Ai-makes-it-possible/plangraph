//! Preflight and edit validation with synthetic stored rows and reference observations.
use super::*;
use super::{
    lookups::read_observations,
    projection::{project, project_with_work},
};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
use std::cell::Cell;

static IDENTITY: MethodDef = method(c"test_resolve_key", identity);

/// Resolve a key unchanged before the synthetic batch starts.
unsafe extern "C" fn identity(original: Raw, args: Raw) -> Raw {
    super::super::super::batch::invoke(original, args, |_, _, args| args.tuple_at(0).map(Some))
}

/// A Store stub with only the methods needed by preflight and the question edit hook.
pub(super) fn store<'py>(py: &'py Python, rows: &Value) -> Object<'py> {
    let store = py
        .module("types")
        .unwrap()
        .method("SimpleNamespace", &[])
        .unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    store
        .set(
            "resolve_key",
            &py.scoped_callable(&IDENTITY, &none).unwrap(),
        )
        .unwrap();
    store
        .set("_batch", &py.json(&json!(true)).unwrap())
        .unwrap();
    set_rows(py, &store, rows);
    store
}

/// Install the exact rows visible at the current synthetic savepoint.
fn set_rows<'py>(py: &'py Python, store: &Object<'py>, rows: &Value) {
    store
        .set("_item", &py.json(rows).unwrap().attr("get").unwrap())
        .unwrap();
}

/// A complete question whose reference is interpreted in its current project.
pub(super) fn question() -> Value {
    json!({"kind":"question", "title":"Before?", "description":description(7),
           "choices":{"options":[{"id":"a","label":"A","consequence":"One."},
                                 {"id":"b","label":"B","consequence":"Two."}],
                      "default":"a", "blocks":"demo:LAMPS"}})
}

/// A description carrying an unqualified pull request.
fn description(number: u64) -> String {
    written_ref(&format!("#{number}"))
}

/// A question description referring to one external fact.
pub(super) fn written_ref(reference: &str) -> String {
    format!("Why: ask.\nHow: pick.\n\nDecision parts:\nRef: {reference}\nLive: no")
}

/// The rehome declared in each batch fixture.
fn rehome() -> Value {
    json!({"op":"rehome", "key":"demo:Q", "new_project":"else"})
}

/// An edit addressed through the question's original key.
pub(super) fn edit(fields: Value) -> Value {
    json!({"op":"edit", "key":"demo:Q", "fields":fields})
}

/// A scoped external fact requested by the question rule.
fn pull(repo: &str, number: u64) -> Reference {
    Reference::Pull {
        repo: repo.into(),
        number,
    }
}

/// Separate edits must grow the projection by fields, even after a rehome.
#[test]
fn projection_regression_does_not_multiply_independent_fields() {
    let Some(py) = interpreter_for(
        module_path!(),
        "projection_regression_does_not_multiply_independent_fields",
    ) else {
        return;
    };
    let store = store(&py, &json!({"demo:Q":question()}));
    let mut ops = vec![rehome()];
    for number in 8..=11 {
        ops.push(edit(json!({"description":description(number)})));
        ops.push(edit(
            json!({"choices":{"refs":[format!("#{}", number + 10)]}}),
        ));
    }
    ops.push(edit(json!({"title":"After?"})));
    let batch = project(&py, &store, &ops).unwrap();
    let retained = batch.retained_fields("else:Q");
    let (wanted, incomplete) = batch.into_lookups();
    assert!(!incomplete);
    for number in [7, 8, 9, 10, 11, 18, 19, 20, 21] {
        assert!(
            wanted.contains_key(&pull("else", number)),
            "missing reference {number}"
        );
    }
    assert!(
        retained <= 10,
        "retained {retained} states for five descriptions and five choices"
    );
}

/// A source that uses its lookup allowance must leave time for the destination.
#[test]
fn projection_regression_slow_source_leaves_time_for_destination() {
    let Some(py) = interpreter_for(
        module_path!(),
        "projection_regression_slow_source_leaves_time_for_destination",
    ) else {
        return;
    };
    let store = store(&py, &json!({"demo:Q":question()}));
    let ops = [rehome(), edit(json!({"title":"After?"}))];
    let (mut wanted, incomplete) = project(&py, &store, &ops).unwrap().into_lookups();
    assert_eq!(wanted.get(&pull("else", 7)), Some(&true));
    assert_eq!(wanted.get(&pull("demo", 7)), Some(&false));
    for slow_first in [false, true] {
        *wanted.get_mut(&pull("demo", 7)).unwrap() = slow_first;
        *wanted.get_mut(&pull("else", 7)).unwrap() = !slow_first;
        // Advance only the synthetic clock when the source uses its window.
        let start = Instant::now();
        let clock = Cell::new(start);
        let observed = read_observations(
            wanted.clone(),
            incomplete,
            start + LOOKUP_BUDGET,
            || clock.get(),
            |reference, allowance| {
                if *reference == pull("demo", 7) {
                    clock.set(allowance);
                    return Ok(None);
                }
                Ok(Some(
                    *reference == pull("else", 7) && clock.get() < allowance,
                ))
            },
        )
        .unwrap();
        assert_eq!(observed.get(&pull("else", 7)), Some(&Some(true)));
        assert_eq!(observed.get(&pull("demo", 7)), Some(&None));
    }
}

/// The later edit validates the row retained by an earlier failed edit's savepoint.
#[test]
fn projection_regression_refused_edit_preserves_reference_through_rehome() {
    let Some(py) = interpreter_for(
        module_path!(),
        "projection_regression_refused_edit_preserves_reference_through_rehome",
    ) else {
        return;
    };
    let row = question();
    let store = store(&py, &json!({"demo:Q":row}));
    let bad = json!({"description":description(999)});
    let title = json!({"title":"After?"});
    let ops = [edit(bad.clone()), rehome(), edit(title.clone())];
    let (wanted, incomplete) = project(&py, &store, &ops).unwrap().into_lookups();
    let observed = read_observations(
        wanted,
        incomplete,
        Instant::now() + LOOKUP_BUDGET,
        Instant::now,
        |reference, _| {
            Ok(Some(
                *reference == pull("demo", 7) || *reference == pull("else", 7),
            ))
        },
    )
    .unwrap();
    assert!(!check_edit(
        &py,
        &store,
        "demo:Q",
        &row,
        bad.as_object().unwrap(),
        &observed
    )
    .unwrap());
    py.clear_exception();
    set_rows(&py, &store, &json!({"else:Q":row}));
    assert!(check_edit(
        &py,
        &store,
        "else:Q",
        &row,
        title.as_object().unwrap(),
        &observed
    )
    .unwrap());
}

/// Exhausted projection work preserves collected facts and marks the uncollected scope unknown.
#[test]
fn projection_regression_work_limit_keeps_collected_facts() {
    let Some(py) = interpreter_for(
        module_path!(),
        "projection_regression_work_limit_keeps_collected_facts",
    ) else {
        return;
    };
    let row = question();
    let store = store(&py, &json!({"demo:Q":row}));
    let title = json!({"title":"After?"});
    let ops = [edit(title.clone()), rehome(), edit(title.clone())];
    let (wanted, incomplete) = project_with_work(&py, &store, &ops, 9)
        .unwrap()
        .into_lookups();
    assert!(incomplete);
    assert_eq!(
        wanted.keys().cloned().collect::<Vec<_>>(),
        [pull("demo", 7)]
    );
    let observed = read_observations(
        wanted,
        incomplete,
        Instant::now() + LOOKUP_BUDGET,
        Instant::now,
        |_, _| Ok(Some(true)),
    )
    .unwrap();
    assert!(check_edit(
        &py,
        &store,
        "demo:Q",
        &row,
        title.as_object().unwrap(),
        &observed
    )
    .unwrap());
    set_rows(&py, &store, &json!({"else:Q":row}));
    assert!(!check_edit(
        &py,
        &store,
        "else:Q",
        &row,
        title.as_object().unwrap(),
        &observed
    )
    .unwrap());
    assert!(py
        .exception_summary()
        .unwrap()
        .contains("reference lookup planning reached its work limit"));
}

/// The writer can use either scope according to whether a preceding move succeeds.
#[test]
fn projection_regression_uses_the_store_selected_scope() {
    let Some(py) = interpreter_for(
        module_path!(),
        "projection_regression_uses_the_store_selected_scope",
    ) else {
        return;
    };
    let row = question();
    let title = json!({"title":"After?"});
    let store = store(&py, &json!({"demo:Q":row}));
    let ops = [
        json!({"op":"create", "item":{"project":"else", "id":"Q"}}),
        rehome(),
        edit(title.clone()),
    ];
    let (wanted, incomplete) = project(&py, &store, &ops).unwrap().into_lookups();
    assert!(wanted.contains_key(&pull("demo", 7)));
    let observed = read_observations(
        wanted,
        incomplete,
        Instant::now() + LOOKUP_BUDGET,
        Instant::now,
        |reference, _| Ok(Some(*reference == pull("else", 7))),
    )
    .unwrap();
    assert!(!check_edit(
        &py,
        &store,
        "demo:Q",
        &row,
        title.as_object().unwrap(),
        &observed
    )
    .unwrap());
    py.clear_exception();
    set_rows(&py, &store, &json!({"else:Q":row}));
    assert!(check_edit(
        &py,
        &store,
        "else:Q",
        &row,
        title.as_object().unwrap(),
        &observed
    )
    .unwrap());

    set_rows(&py, &store, &json!({"demo:Q":row, "else:Q":row}));
    let (wanted, _) = project(&py, &store, &[rehome(), edit(title)])
        .unwrap()
        .into_lookups();
    assert_eq!(wanted.into_keys().collect::<Vec<_>>(), [pull("demo", 7)]);
}

/// After a description changes, the current document can open despite a stalled old decision.
#[test]
fn followup_old_decision_leaves_current_document_time() {
    let Some(py) = interpreter_for(
        module_path!(),
        "followup_old_decision_leaves_current_document_time",
    ) else {
        return;
    };
    let mut row = question();
    row["description"] = json!(written_ref("D-7"));
    let store = store(&py, &json!({"demo:Q":row}));
    let document = Reference::Document {
        repo: "demo".into(),
        path: "doc.md".into(),
    };
    let old = Reference::Decision("D-7".into());
    let ops = [
        edit(json!({"description":written_ref("doc:doc.md")})),
        edit(json!({"title":"After?"})),
    ];
    let (wanted, incomplete) = project(&py, &store, &ops).unwrap().into_lookups();
    let start = Instant::now();
    let clock = Cell::new(start);
    let mut decision_windows = Vec::new();
    let seen = read_observations(
        wanted.clone(),
        incomplete,
        start + LOOKUP_BUDGET,
        || clock.get(),
        |reference, limit| {
            if *reference == old {
                decision_windows.push(limit - clock.get());
                clock.set(limit);
                return Ok(None);
            }
            Ok(Some(clock.get() < limit))
        },
    )
    .unwrap();
    assert_eq!(seen.get(&document), Some(&Some(true)));
    assert_eq!(wanted.get(&old), Some(&false));
    assert_eq!(wanted.get(&document), Some(&true));
    assert_eq!(decision_windows, [Duration::from_secs(1)]);
}

/// Independent lane moves leave enough work to plan a later question edit.
#[test]
fn followup_independent_rehomes_leave_question_budget() {
    let Some(py) = interpreter_for(
        module_path!(),
        "followup_independent_rehomes_leave_question_budget",
    ) else {
        return;
    };
    let mut rows = json!({"demo:Q":question()});
    let mut ops = Vec::new();
    for index in 0..220 {
        let key = format!("demo:L{index}");
        rows[&key] = json!({"kind":"lane"});
        ops.push(json!({"op":"rehome", "key":key, "new_project":"else"}));
    }
    ops.push(edit(json!({"description":written_ref("doc:doc.md")})));
    let store = store(&py, &rows);
    let (wanted, incomplete) = project(&py, &store, &ops).unwrap().into_lookups();
    assert!(
        !incomplete
            && wanted.contains_key(&Reference::Document {
                repo: "demo".into(),
                path: "doc.md".into()
            }),
        "question lookup omitted after unrelated rehomes"
    );
}
