#![cfg(unix)]

use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyList, PySet, PyString, PyTuple},
};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex},
};

/// Save the writer result and its serving receipt as separate existing run records.
fn record(root: &Path, id: &str, value: Value) {
    let dir = root.join(id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("record.json"), value.to_string()).unwrap();
}

#[test]
fn merge_close_uses_a_batch_vote_and_keeps_ordinary_citations_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let origin = "https://example.test/fleet/fixture.git";
    assert!(pg_worker_core::git_test_support::command(tmp.path())
        .args(["init", "-q", repo.to_str().unwrap()])
        .status()
        .unwrap()
        .success());
    assert!(pg_worker_core::git_test_support::command(&repo)
        .args(["remote", "add", "origin", origin])
        .status()
        .unwrap()
        .success());
    let runs = tmp.path().join("runs");
    let head = "a".repeat(40);
    let binding = json!({"head_sha":head,"base_sha":"b".repeat(40),"diff_sha256":"c".repeat(64)});
    let answer = "FILES READ: src/item.rs\nVERDICT: ACCEPT\nTEST-GAMING: no\n";
    let seat = json!({
        "run_id":"run-seat","head_sha":head,"role":"review","host":"fixture",
        "native_writer_run":"run-writer","item_key":"demo:ITEM",
        "served_family":"google","served_model":"gemini-test","witness_kind":"native_harness",
        "status":"completed","exit_code":0,"stdout_tail":answer,"review_binding":binding,
        "completion":{"head_sha":head,"review_binding":binding,"finish_reason":"stop"},
        "attempts":[{"status":"completed","served_model":"gemini-test","witness_kind":"native_harness"}]
    });
    record(&runs, "run-seat", seat.clone());
    let mut cited = seat;
    cited["run_id"] = json!("run-cited");
    cited["native_writer_run"] = Value::Null;
    record(&runs, "run-cited", cited.clone());
    let writer = json!({
        "role":"implement","run_id":"run-writer","host":"fixture",
        "batch_review_receipts":{"run-seat":{
            "run_id":"run-seat","head":head,"host":"fixture","verdict":"ACCEPT","text":answer,
            "batch_vote":{"repository":"fleet/fixture","item_keys":["demo:ITEM"]}
        }}
    });
    record(&runs, "run-writer", writer);
    cited["completion"]["head_sha"] = json!("d".repeat(40));
    cited["run_id"] = json!("run-contradictory");
    record(&runs, "run-contradictory", cited);

    let actual = Python::attach(|py| exercise(py, &repo, &runs, &head)).unwrap();
    let refuses = [
        "evidence_unverified",
        "NO-WITNESS demo:ITEM: cited review unavailable or unwitnessed",
    ];
    assert_eq!(
        actual,
        json!([["run-seat"], refuses, refuses, refuses, ["run-cited"]])
    );
}

/// Drive the real merge-close preview with isolated merge and storage adapters.
fn exercise(py: Python<'_>, repo: &Path, runs: &Path, head: &str) -> PyResult<Value> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
    py.import("sys")?
        .getattr("path")?
        .call_method1("insert", (0, source.to_string_lossy().as_ref()))?;
    py.import("os")?
        .getattr("environ")?
        .set_item("PG_KEEPER_POLICY_BIN", env!("CARGO_BIN_EXE_plangraph"))?;
    let spawner = py
        .import("plangraph.keeper.evidence_spawner")?
        .getattr("SpawnerRecordAdapter")?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("local_runs", runs)?;
    kwargs.set_item("local_host", "fixture")?;
    let spawner = spawner.call((py.None(),), Some(&kwargs))?.unbind();
    let waiver = py
        .import("plangraph.keeper.store_waiver")?
        .getattr("WaiverMixin")?;
    let runs_mixin = py
        .import("plangraph.keeper.store_runs")?
        .getattr("RunsMixin")?;
    let bases = PyTuple::new(py, [waiver, runs_mixin])?;
    let close = py
        .import("builtins")?
        .getattr("type")?
        .call1(("CloseFixture", bases, PyDict::new(py)))?
        .call0()?;
    close.setattr("require_seats", true)?;
    let namespace = py.import("types")?.getattr("SimpleNamespace")?;
    let git = namespace.call0()?;
    returns(
        &git,
        "repo_path",
        PyString::new(py, &repo.to_string_lossy()).into_any(),
    )?;
    let git = git.unbind();
    method(&close, "_adapter", move |args, _| {
        let adapter = if args.get_item(0)?.extract::<String>()? == "spawner_records" {
            &spawner
        } else {
            &git
        };
        Ok(adapter.clone_ref(args.py()))
    })?;
    for name in ["_require_role", "_assert_unlocked", "_live_status"] {
        returns(&close, name, py.None().into_bound(py))?;
    }
    for name in ["_evidence", "_deploy_pending"] {
        returns(&close, name, PyList::empty(py).into_any())?;
    }
    returns(&close, "_merged_cited_parts", PyDict::new(py).into_any())?;
    returns(
        &close,
        "_landing_floor",
        0_i64.into_pyobject(py)?.into_any(),
    )?;
    returns(
        &close,
        "_card_requires_non_anthropic_seats",
        false.into_pyobject(py)?.to_owned().into_any(),
    )?;
    returns(
        &close,
        "_merged_writer_families",
        PySet::new(py, ["openai"])?.into_any(),
    )?;
    returns(
        &close,
        "_decisions_snapshot",
        py.import("contextlib")?.getattr("nullcontext")?.call0()?,
    )?;
    method(&close, "_with_merge_repo", |args, _| {
        Ok(args.get_item(0)?.unbind())
    })?;
    method(&close, "_manual_deploy_scan", |args, _| {
        let py = args.py();
        Ok(PyTuple::new(
            py,
            [
                args.get_item(0)?,
                py.None().into_bound(py),
                PySet::empty(py)?.into_any(),
            ],
        )?
        .into_any()
        .unbind())
    })?;
    returns(
        &close,
        "_merged_go_proof",
        PyTuple::new(
            py,
            [PyString::new(py, head).into_any(), py.None().into_bound(py)],
        )?
        .into_any(),
    )?;
    let decisions = namespace.call0()?;
    returns(
        &decisions,
        "text",
        PyString::new(py, &format!("GO {head}")).into_any(),
    )?;
    let context = namespace.call0()?;
    context.setattr("decisions", decisions)?;
    returns(&close, "_ctx", context)?;

    let seats = Arc::new(Mutex::new(Vec::<String>::new()));
    let recorded = seats.clone();
    method(&close, "_merged_seats", move |args, _| {
        assert_eq!(args.get_item(1)?.extract::<Vec<String>>()?, ["google"]);
        *recorded.lock().unwrap() = args
            .get_item(3)?
            .try_iter()?
            .map(|seat| seat?.get_item("run_id")?.extract::<String>())
            .collect::<PyResult<_>>()?;
        Ok(args.get_item(1)?.unbind())
    })?;

    let mut output = Vec::new();
    let cases: [&[&str]; 5] = [
        &[],
        &["run-contradictory"],
        &["run-missing"],
        &[],
        &["run-cited"],
    ];
    for (index, ids) in cases.into_iter().enumerate() {
        if index == 3 {
            fs::remove_file(runs.join("run-writer/record.json")).unwrap();
        }
        let item = PyDict::new(py);
        item.set_item("key", "demo:ITEM")?;
        item.set_item("project", "demo")?;
        item.set_item("epoch", 1)?;
        item.set_item("run_ids", json!(ids).to_string())?;
        item.set_item("state", "in_review")?;
        item.set_item("review_tier", "standard")?;
        returns(&close, "_get_or_refuse", item.into_any())?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("dry_run", true)?;
        output.push(
            match close.call_method(
                "_close_merged",
                ("router", "demo:ITEM", "D-5504", py.None(), 0),
                Some(&kwargs),
            ) {
                Ok(result) => {
                    assert!(result.get_item("would_close")?.extract::<bool>()?);
                    assert_eq!(result.get_item("next_state")?.extract::<String>()?, "done");
                    json!(*seats.lock().unwrap())
                }
                Err(error) => {
                    let code = error.value(py).getattr("code")?.extract::<String>()?;
                    let message = error.value(py).getattr("msg")?.extract::<String>()?;
                    json!([code, message])
                }
            },
        );
    }
    Ok(json!(output))
}

/// Bind a Rust fixture method to the instance used by the Python merge-close implementation.
fn method<F>(object: &Bound<'_, PyAny>, name: &str, function: F) -> PyResult<()>
where
    F: Fn(&Bound<'_, PyTuple>, Option<&Bound<'_, PyDict>>) -> PyResult<Py<PyAny>> + Send + 'static,
{
    object.setattr(
        name,
        PyCFunction::new_closure(object.py(), None, None, function)?,
    )
}

/// Bind a fixture method with a fixed answer.
fn returns(object: &Bound<'_, PyAny>, name: &str, value: Bound<'_, PyAny>) -> PyResult<()> {
    let value = value.unbind();
    method(object, name, move |args, _| Ok(value.clone_ref(args.py())))
}
