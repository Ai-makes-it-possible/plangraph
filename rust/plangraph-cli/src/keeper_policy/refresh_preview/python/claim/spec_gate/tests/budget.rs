//! A claim's packet read gets only what is left of the preflight budget.
use super::super::super::super::super::daemon::test_support::interpreter_for;
use super::{claim, get, records, repository, run, with_fixture, VERBS};
use crate::keeper_policy::spec_gate::STALL_MS;
use pyo3::prelude::*;
use std::{
    sync::atomic::Ordering::SeqCst,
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
