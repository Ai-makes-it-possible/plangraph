//! A claim's packet read stays inside its preflight budget, on a scaled clock.
use super::super::super::super::super::daemon::test_support::interpreter_for;
use super::{get, repository, run, VERBS};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyTuple},
};
use std::sync::{
    atomic::{AtomicU64, Ordering::SeqCst},
    Arc, Mutex,
};

/// What the claim answered, what it wrote and the limits it asked the Store's budget for.
type Seen = (String, String, Vec<f64>);

/// Claim `demo:READY` while pinning main for its packet takes 31 of the Store's 30 seconds.
fn slow_claim(py: Python<'_>) -> PyResult<Seen> {
    let timing = py.import("plangraph.keeper.timing")?;
    let fixture = timing.getattr("fixture")?;
    let store = fixture.get_item("store")?;
    fixture.get_item("define")?.call1((vec!["READY"],))?;
    let seconds = Arc::new(AtomicU64::new(0));
    let now = seconds.clone();
    let monotonic = PyCFunction::new_closure(py, None, None, move |_, _| -> PyResult<u64> {
        Ok(now.load(SeqCst))
    })?;
    let git = store.getattr("ctx")?.get_item("git")?;
    let pin = git.getattr("ref_commit")?.unbind();
    let slow_pin = PyCFunction::new_closure(
        py,
        None,
        None,
        move |args: &Bound<'_, PyTuple>, _: Option<&Bound<'_, PyDict>>| -> PyResult<Py<PyAny>> {
            let head = pin.call1(args.py(), args)?;
            seconds.fetch_add(31, SeqCst);
            Ok(head)
        },
    )?;
    let limits = Arc::new(Mutex::new(Vec::new()));
    let (asked, budget) = (limits.clone(), timing.getattr("io_timeout")?.unbind());
    let io_timeout = PyCFunction::new_closure(
        py,
        None,
        None,
        move |args: &Bound<'_, PyTuple>, _: Option<&Bound<'_, PyDict>>| -> PyResult<Py<PyAny>> {
            asked.lock().unwrap().push(args.get_item(0)?.extract()?);
            budget.call1(args.py(), args)
        },
    )?;
    let clock = PyDict::new(py);
    clock.set_item("monotonic", monotonic)?;
    let clock = py
        .import("types")?
        .getattr("SimpleNamespace")?
        .call((), Some(&clock))?;
    timing.setattr("time", clock)?;
    timing.setattr("io_timeout", io_timeout)?;
    git.setattr("ref_commit", slow_pin)?;
    let lead = fixture.get_item("lead")?;
    let claim = match store.call_method1("claim", (&lead, "demo:READY")) {
        Ok(reply) => format!("claimed {reply}"),
        Err(refused) => refused.value(py).to_string(),
    };
    let sql = "SELECT state || ' ' || (SELECT COUNT(*) FROM audit_log) FROM items \
               WHERE key='demo:READY'";
    let wrote = store
        .getattr("conn")?
        .call_method1("execute", (sql,))?
        .call_method0("fetchone")?
        .get_item(0)?
        .extract()?;
    let limits = limits.lock().unwrap().clone();
    Ok((claim, wrote, limits))
}

#[test]
fn a_claim_past_its_preflight_budget_is_refused_before_any_write() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_claim_past_its_preflight_budget_is_refused_before_any_write",
    ) else {
        return;
    };
    let (_dir, namespace) = repository(&py);
    run(&py, &namespace, VERBS);
    let class = get(&py, &namespace, "store").attr("__class__").unwrap();
    py.bind_spec_gate(&class, &get(&py, &namespace, "settings"))
        .unwrap();
    py.module("plangraph.keeper.timing")
        .unwrap()
        .set("fixture", &namespace)
        .unwrap();
    let (claim, wrote, limits) = pyo3::Python::attach(slow_claim).unwrap();
    assert_eq!(
        claim,
        "conflict: claim preflight exceeded its deadline during spec gate"
    );
    assert_eq!(wrote, "open 0");
    // The packet read asks the budget for its own ten seconds.
    assert!(limits.contains(&10.0), "{limits:?}");
}
