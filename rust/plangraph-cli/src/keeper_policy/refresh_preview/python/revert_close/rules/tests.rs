//! What one automatic close page reads, and how long it keeps it.
use super::*;
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;

static ROWS: MethodDef = method(c"test_decision_rows", rows);

/// An empty decisions document that records the time it was given to be read.
unsafe extern "C" fn rows(seen: Raw, args: Raw) -> Raw {
    invoke(seen, args, |py, seen, _| {
        let timing = py.module("plangraph.keeper.timing")?;
        let left = timing.method("io_timeout", &[&py.int(999)?])?;
        seen.method("append", &[&left])?;
        py.dict().map(Some)
    })
}

fn mock(py: &Python) -> Result<Object<'_>> {
    py.module("unittest.mock")?.attr("Mock")?.call(&[], &[])
}

fn returning<'py>(py: &'py Python, value: &Object<'py>) -> Result<Object<'py>> {
    py.module("unittest.mock")?
        .attr("Mock")?
        .call(&[], &[("return_value", value)])
}

fn reversal(seq: i64) -> Value {
    json!({"seq":seq,"ts":"2026-01-02T00:00:00Z","payload":{"decision_floor":1}})
}

fn count(value: &Object<'_>) -> usize {
    value.method("__len__", &[]).unwrap().decode_json().unwrap()
}

#[test]
fn a_page_reads_the_decisions_once_and_only_for_an_older_landing() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_page_reads_the_decisions_once_and_only_for_an_older_landing",
    ) else {
        return;
    };
    let seen = py.json(&json!([])).unwrap();
    let decisions = mock(&py).unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    decisions.set("_path", &none).unwrap();
    decisions
        .set("_rows_strict", &py.scoped_callable(&ROWS, &seen).unwrap())
        .unwrap();
    let context = py.module("contextlib").unwrap();
    let context = context.method("nullcontext", &[]).unwrap();
    decisions
        .set("snapshot", &returning(&py, &context).unwrap())
        .unwrap();
    let store = mock(&py).unwrap();
    for (name, value) in [
        ("_adapter", decisions.owned()),
        ("_merge_project", py.text("demo").unwrap()),
    ] {
        store.set(name, &returning(&py, &value).unwrap()).unwrap();
    }
    let hook = |merged_at: &str| {
        let proofs = json!([{"pr":1,"head":"a".repeat(40),"merged_at":merged_at}]);
        let original = returning(&py, &py.json(&proofs).unwrap()).unwrap();
        py.scoped_callable(&PROOFS, &original).unwrap()
    };
    let older = hook("2026-01-01T00:00:00Z");
    let item = |key: &str| py.json(&json!({"key":key,"project":"demo"})).unwrap();
    in_page(|| {
        for key in ["demo:A", "demo:B"] {
            saw(key, &reversal(7));
        }
        let kept = hook("2026-01-03T00:00:00Z")
            .call(&[&store, &item("demo:A")], &[])
            .unwrap();
        assert_eq!((count(&kept), count(&seen)), (1, 0));
        for key in ["demo:A", "demo:B"] {
            let reply = older
                .call_preserving_error(&[&store, &item(key)], || Ok(()))
                .unwrap();
            assert!(reply.is_none());
            assert!(py.exception_summary().unwrap().contains("close_reverted"));
        }
    });
    let left: Vec<f64> = seen.decode_json().unwrap();
    assert!(left.len() == 1 && left[0] <= 10.0, "{left:?}");
    // Nothing the page read outlives it.
    assert!(PAGE.with_borrow(Option::is_none));
    let kept = older.call(&[&store, &item("demo:A")], &[]).unwrap();
    assert_eq!(count(&kept), 1);
}

#[test]
fn a_go_row_withdrawn_within_a_page_does_not_close_the_next_candidate() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_go_row_withdrawn_within_a_page_does_not_close_the_next_candidate",
    ) else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("DECISIONS.md");
    let head = "a".repeat(40);
    let row = format!("| D-5 | operator | GO #1 GO-HEAD {head} |\n");
    let table = format!("| id | by | decision |\n|---|---|---|\n{row}");
    std::fs::write(&file, &table).unwrap();
    let decisions = py
        .module("plangraph.keeper.evidence_decisions")
        .unwrap()
        .method(
            "DecisionsAdapter",
            &[&py.text(file.to_str().unwrap()).unwrap()],
        )
        .unwrap();
    let store = mock(&py).unwrap();
    for (name, value) in [
        ("_adapter", decisions.owned()),
        ("_merge_project", py.text("demo").unwrap()),
    ] {
        store.set(name, &returning(&py, &value).unwrap()).unwrap();
    }
    let proofs = json!([{"pr":1,"head":head,"merged_at":"2026-01-01T00:00:00Z"}]);
    let original = returning(&py, &py.json(&proofs).unwrap()).unwrap();
    let hook = py.scoped_callable(&PROOFS, &original).unwrap();
    let item = |key: &str| py.json(&json!({"key":key,"project":"demo"})).unwrap();
    in_page(|| {
        for key in ["demo:A", "demo:B"] {
            saw(key, &reversal(7));
        }
        let kept = hook.call(&[&store, &item("demo:A")], &[]).unwrap();
        assert_eq!(count(&kept), 1);
        std::fs::write(
            &file,
            format!("{table}| D-6 | operator | withdraws D-5 |\n"),
        )
        .unwrap();
        let reply = hook
            .call_preserving_error(&[&store, &item("demo:B")], || Ok(()))
            .unwrap();
        assert!(reply.is_none());
        assert!(py.exception_summary().unwrap().contains("close_reverted"));
    });
}

#[test]
fn a_stored_proof_is_made_anew_under_another_reversal_or_other_decisions() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_stored_proof_is_made_anew_under_another_reversal_or_other_decisions",
    ) else {
        return;
    };
    let view = mock(&py).unwrap();
    let project = returning(&py, &py.text("demo").unwrap()).unwrap();
    view.set("_merge_project", &project).unwrap();
    let original = returning(&py, &py.json(&json!([1])).unwrap()).unwrap();
    view.set("_merged_auto_proofs", &original).unwrap();
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("DECISIONS.md");
    std::fs::write(&file, "one").unwrap();
    let decisions = mock(&py).unwrap();
    let path = py.text(file.to_str().unwrap()).unwrap();
    decisions.set("_path", &path).unwrap();
    let no = py.module("builtins").unwrap().attr("False").unwrap();
    decisions.set("_from_origin", &no).unwrap();
    let adapter = returning(&py, &decisions).unwrap();
    view.set("_adapter", &adapter).unwrap();
    py.bind_frozen_apply(&mock(&py).unwrap(), &view, &mock(&py).unwrap())
        .unwrap();
    let frozen = view.attr("_merged_auto_proofs").unwrap();
    let item = py.json(&json!({"key":"demo:A"})).unwrap();
    let made = || -> i64 { original.attr("call_count").unwrap().decode_json().unwrap() };
    in_page(|| {
        for (seq, text, total) in [(1, "one", 1), (2, "one", 2), (2, "another", 3)] {
            saw("demo:A", &reversal(seq));
            std::fs::write(&file, text).unwrap();
            for _ in 0..2 {
                frozen.call(&[&item], &[]).unwrap();
                assert_eq!(made(), total);
            }
        }
    });
}
