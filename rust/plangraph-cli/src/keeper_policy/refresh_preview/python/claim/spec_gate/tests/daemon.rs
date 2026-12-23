//! The daemon installs the gate before it answers its first request.
use super::super::super::super::super::daemon::test_support::interpreter_for;
use super::{claim, repository, route, run, VERBS};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyTuple},
};
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::PermissionsExt as _,
    sync::{Arc, Mutex},
};

/// A claim and the gate's route, against what is installed at this moment.
fn first_requests(py: Python<'_>) -> PyResult<(Result<u64, String>, Value)> {
    let daemon = py.import("plangraph.keeper.daemon")?;
    let fixture = daemon.getattr("fixture")?;
    let store = fixture.get_item("store")?;
    // The fixture's tables under the daemon's Store class: the claim door found is the served one.
    let class = py.import("plangraph.keeper.store")?.getattr("Store")?;
    let bases = PyTuple::new(py, [fixture.get_item("Store")?, class])?;
    let served =
        py.import("builtins")?
            .getattr("type")?
            .call1(("Served", bases, PyDict::new(py)))?;
    store.setattr("__class__", served)?;
    fixture.get_item("define")?.call1((vec!["BARE"],))?;
    let claimed = claim(&fixture, "BARE")?;
    let report = route(&fixture, json!({"report_hours":24}))?;
    Ok((claimed, report))
}

/// What the stand-in heard.
type Heard = Arc<Mutex<Option<(Result<u64, String>, Value)>>>;

/// Stand in for the serving loop with one that asks both doors while it "serves".
fn serve_first_requests(told: Heard) {
    pyo3::Python::attach(|py| -> PyResult<()> {
        let serve = PyCFunction::new_closure(
            py,
            None,
            None,
            move |args: &Bound<'_, PyTuple>, _: Option<&Bound<'_, PyDict>>| -> PyResult<i32> {
                *told.lock().unwrap() = Some(first_requests(args.py())?);
                Ok(0)
            },
        )?;
        py.import("plangraph.keeper.daemon")?.setattr("run", serve)
    })
    .unwrap();
}

/// Only the serving loop is replaced, by one that asks as the first requests would: the gate must
/// be installed by then, with the mode of the config file.
#[test]
fn the_daemon_installs_the_gate_before_it_serves() {
    let Some(py) = interpreter_for(
        module_path!(),
        "the_daemon_installs_the_gate_before_it_serves",
    ) else {
        return;
    };
    let (dir, namespace) = repository(&py);
    let file = dir.path().join("keeper.json");
    let config = json!({"repos":{"demo":{
        "path":dir.path().join("repo"), "ref":"main", "spec_gate":"refuse"}}});
    fs::write(&file, config.to_string()).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let config = py
        .module("plangraph.keeper.config")
        .unwrap()
        .method("load_config", &[&py.text(file.to_str().unwrap()).unwrap()])
        .unwrap();
    run(&py, &namespace, VERBS);
    py.module("plangraph.keeper.daemon")
        .unwrap()
        .set("fixture", &namespace)
        .unwrap();
    let told = Heard::default();
    serve_first_requests(told.clone());
    assert_eq!(py.run_daemon(&config, &py.dict().unwrap()), Ok(0));
    let refused = "needs_spec: demo:BARE: docs/specs/BARE.md is not on main".to_owned();
    let recorded = json!({"demo":{"needs_spec":{"starts":1, "keys":["demo:BARE"]}}});
    assert_eq!(*told.lock().unwrap(), Some((Err(refused), recorded)));
}
