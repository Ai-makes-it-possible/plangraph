//! Compare the original and native replies and database journals as serialized bytes.
use super::{
    behavior::{cancel, edit, priority, Case},
    fixture, install, interpreter,
};
use pyo3::{
    prelude::*,
    types::{PyDict, PyList, PyTuple},
};
use serde_json::{json, Value};

/// All accepted and refused fixture cases preserve their original wire and journal data.
#[test]
fn answers_equal_the_recorded_ones() {
    let Some(py) = interpreter(module_path!(), "answers_equal_the_recorded_ones") else {
        return;
    };
    let before = Python::attach(record).unwrap();
    install(&py).unwrap();
    let after = Python::attach(record).unwrap();
    assert_eq!(after, before);
}

/// Record the same route outcomes for router, a granted lead and oversight.
fn record(py: Python<'_>) -> PyResult<String> {
    let case = Case::new(py)?;
    let options = PyDict::new(py);
    let results = PyList::empty(py);
    options.set_item("dry_run", true)?;
    results.append(reply(
        &case,
        &case.router,
        json!([priority(), edit()]),
        &options,
    )?)?;
    options.clear();
    let mut missing = cancel();
    missing["key"] = json!("demo:MISSING");
    let mut second = cancel();
    second["key"] = json!("demo:MISSING2");
    results.append(reply(
        &case,
        &case.router,
        json!([cancel(), missing, second]),
        &options,
    )?)?;
    results.append(reply(
        &case,
        &case.router,
        json!([cancel(), edit(), priority()]),
        &options,
    )?)?;
    let auth = py.import("plangraph.keeper.auth")?;
    let token = auth.call_method1("add_principal", (&case.raw, "lead", "l1", ["demo"]))?;
    let lead = auth.call_method1("authenticate", (&case.raw, token))?;
    case.store
        .call_method1("grant_apply", (&case.router, "lead", "demo"))?;
    let mut lead_op = priority();
    lead_op["key"] = json!("demo:K0002");
    results.append(reply(&case, &lead, json!([priority(), lead_op]), &options)?)?;
    let patch_options = PyDict::new(py);
    patch_options.set_item("return_value", "fixture-token")?;
    let patch = py.import("unittest.mock")?.call_method(
        "patch",
        ("plangraph.keeper.store_oversight.secrets.token_urlsafe",),
        Some(&patch_options),
    )?;
    let oversight = super::super::request::in_context(&patch, |_| {
        fixture::oversight(&case.raw, &case.store, &case.router)
    })?;
    let oversight_op = json!({
        "op":"priority", "key":"demo:K0002", "priority":5,
        "reason":"Fixture priority", "finding":"fixture-1"
    });
    options.set_item("batch_ref", "fixture")?;
    options.set_item("dry_run", true)?;
    results.append(reply(&case, &oversight, json!([oversight_op]), &options)?)?;
    options.del_item("dry_run")?;
    results.append(reply(&case, &oversight, json!([oversight_op]), &options)?)?;
    let mut refused = cancel();
    refused["reason"] = json!("Fixture refusal");
    refused["finding"] = json!("fixture-2");
    results.append(reply(&case, &oversight, json!([refused]), &options)?)?;
    for sql in [
        "UPDATE items SET fixes='demo:K0005' WHERE key IN ('demo:K0008','demo:K0009')",
        "INSERT INTO edges(src,dst) VALUES ('demo:K0002','demo:K0006'),('demo:K0002','demo:K0007')",
    ] {
        case.raw.call_method1("execute", (sql,))?;
    }
    results.append(reply(
        &case,
        &case.router,
        json!([{"op":"edit","key":"demo:K0002","fields":{"fixes":"K0005"}}, priority()]),
        &options,
    )?)?;
    results.append(reply(
        &case,
        &case.router,
        json!([{"op":"edit","key":"demo:K0002","fields":{"depends_on":["K0006","K0008"]}}]),
        &options,
    )?)?;
    for sql in [
        "SELECT * FROM events ORDER BY seq",
        "SELECT * FROM oversight_ops ORDER BY id",
        "SELECT * FROM edges ORDER BY src,dst",
    ] {
        let rows = PyList::empty(py);
        for row in case.raw.call_method1("execute", (sql,))?.try_iter()? {
            rows.append(py.get_type::<PyList>().call1((row?,))?)?;
        }
        results.append(rows)?;
    }
    let formats = PyDict::new(py);
    formats.set_item("ensure_ascii", false)?;
    formats.set_item("separators", (",", ":"))?;
    py.import("json")?
        .call_method("dumps", (results,), Some(&formats))?
        .extract()
}

/// Capture the original refusal code and message as part of the parity record.
fn reply<'py>(
    case: &Case<'py>,
    principal: &Bound<'py, PyAny>,
    ops: Value,
    options: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = case.store.py();
    let ops = fixture::payload(py, ops)?;
    match case
        .store
        .call_method("apply_ops", (principal, ops), Some(options))
    {
        Err(error)
            if error
                .value(py)
                .is_instance(&py.import("plangraph.keeper.errors")?.getattr("Refused")?)? =>
        {
            let refusal = error.value(py);
            PyTuple::new(py, [refusal.getattr("code")?, refusal.getattr("msg")?])
                .map(Bound::into_any)
        }
        reply => reply,
    }
}
