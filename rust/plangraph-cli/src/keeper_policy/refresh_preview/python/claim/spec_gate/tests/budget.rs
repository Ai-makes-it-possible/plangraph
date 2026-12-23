//! The gate has one deadline: fetch, pin and read get only what is left of it.
use super::super::super::super::super::daemon::test_support::interpreter_for;
use super::{claim, get, records, repository, run, with_fixture, VERBS};
use crate::keeper_policy::spec_gate::STALL_MS;
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyTuple},
};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        Arc,
    },
    time::{Duration, Instant},
};

#[test]
fn a_read_that_outlasts_the_claim_budget_ends_at_it_and_writes_nothing() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_read_that_outlasts_the_claim_budget_ends_at_it_and_writes_nothing",
    ) else {
        return;
    };
    let (_dir, namespace) = repository(&py);
    run(&py, &namespace, VERBS);
    let class = get(&py, &namespace, "store").attr("__class__").unwrap();
    py.bind_spec_gate(&class, &get(&py, &namespace, "settings"))
        .unwrap();
    // The read takes five seconds; the claim has one and a half.
    STALL_MS.store(5000, SeqCst);
    with_fixture(&py, &namespace, |fixture| {
        let store = fixture.get_item("store")?;
        store.setattr("claim_preflight_s", 1.5)?;
        fixture.get_item("define")?.call1((vec!["READY"],))?;
        let asked = Instant::now();
        let answer = claim(fixture, "READY")?;
        // Ten seconds, the read's own limit, would have let it finish after five.
        let waited = asked.elapsed();
        assert!(waited < Duration::from_secs(4), "{waited:?}");
        let late = "conflict: claim preflight exceeded its deadline during spec gate";
        assert_eq!(answer, Err(late.to_owned()));
        assert!(records(fixture)?.is_empty());
        let state: String = store
            .call_method1("_item", ("demo:READY",))?
            .get_item("state")?
            .extract()?;
        assert_eq!(state, "open");
        Ok(())
    });
}

/// A fetch that takes longer than the gate has: main is not pinned after it, and the claim is
/// noticed as unreadable.
#[test]
fn a_slow_fetch_leaves_nothing_more_to_start() {
    let Some(py) = interpreter_for(module_path!(), "a_slow_fetch_leaves_nothing_more_to_start")
    else {
        return;
    };
    let (_dir, namespace) = repository(&py);
    run(&py, &namespace, VERBS);
    let class = get(&py, &namespace, "store").attr("__class__").unwrap();
    py.bind_spec_gate(&class, &get(&py, &namespace, "settings"))
        .unwrap();
    with_fixture(&py, &namespace, |fixture| {
        let py = fixture.py();
        fixture.get_item("define")?.call1((vec!["READY"],))?;
        // The gate's ten seconds are one second here; the claim keeps its thirty.
        let timing = py.import("plangraph.keeper.timing")?;
        let budget = timing.getattr("io_timeout")?.unbind();
        let shorter = PyCFunction::new_closure(
            py,
            None,
            None,
            move |args: &Bound<'_, PyTuple>,
                  _: Option<&Bound<'_, PyDict>>|
                  -> PyResult<Py<PyAny>> {
                if args.get_item(0)?.extract::<f64>()? == 10.0 {
                    return Ok(1.0_f64.into_pyobject(args.py())?.into_any().unbind());
                }
                budget.call1(args.py(), args)
            },
        )?;
        timing.setattr("io_timeout", shorter)?;
        let git = fixture.get_item("store")?.getattr("ctx")?.get_item("git")?;
        let fetched = Arc::new(AtomicBool::new(false));
        let done = fetched.clone();
        let fetch = PyCFunction::new_closure(py, None, None, move |_, _| -> PyResult<bool> {
            std::thread::sleep(Duration::from_millis(1500));
            done.store(true, SeqCst);
            Ok(false)
        })?;
        let pins = Arc::new(AtomicUsize::new(0));
        let (late, counted) = (fetched.clone(), pins.clone());
        let pin = git.getattr("ref_commit")?.unbind();
        let spy = PyCFunction::new_closure(
            py,
            None,
            None,
            move |args: &Bound<'_, PyTuple>,
                  _: Option<&Bound<'_, PyDict>>|
                  -> PyResult<Py<PyAny>> {
                if late.load(SeqCst) {
                    counted.fetch_add(1, SeqCst);
                }
                pin.call1(args.py(), args)
            },
        )?;
        git.setattr("_maybe_fetch", fetch)?;
        git.setattr("ref_commit", spy)?;
        assert_eq!(claim(fixture, "READY")?, Ok(1));
        assert!(fetched.load(SeqCst), "the fetch did not run");
        assert_eq!(pins.load(SeqCst), 0, "main was pinned past the deadline");
        let noticed = "demo:READY unknown mode=notice \
                       main of the project's repository was not read in time";
        assert_eq!(records(fixture)?, [noticed]);
        Ok(())
    });
}
