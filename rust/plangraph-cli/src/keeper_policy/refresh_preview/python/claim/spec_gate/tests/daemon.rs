//! The daemon installs the gate before it answers its first request.
use super::super::super::super::super::daemon::test_support::interpreter_for;
use super::{repository, run, VERBS};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyTuple},
};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::PermissionsExt as _,
    sync::{Arc, Mutex},
};

/// A claim and a question of a writer start, against what is installed at this moment.
fn first_requests(py: Python<'_>) -> PyResult<[String; 2]> {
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
    let lead = fixture.get_item("lead")?;
    let claim = match store.call_method1("claim", (&lead, "demo:BARE")) {
        Ok(reply) => format!("claimed {reply}"),
        Err(refused) => refused.value(py).to_string(),
    };
    let body = PyDict::new(py);
    body.set_item("keys", vec!["demo:BARE"])?;
    body.set_item("path", "hand")?;
    let routes = py.import("plangraph.keeper.api_routes")?;
    let told = routes
        .getattr("ROUTER_VERBS")?
        .get_item("spec_gate")?
        .call1((&store, &lead, body, py.None()))?;
    Ok([claim, told.get_item("refused")?.str()?.to_string()])
}

/// Stand in for the serving loop with one that asks both doors while it "serves".
fn serve_first_requests(told: Arc<Mutex<Vec<String>>>) {
    pyo3::Python::attach(|py| -> PyResult<()> {
        let serve = PyCFunction::new_closure(
            py,
            None,
            None,
            move |args: &Bound<'_, PyTuple>, _: Option<&Bound<'_, PyDict>>| -> PyResult<i32> {
                told.lock().unwrap().extend(first_requests(args.py())?);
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
    let told = Arc::new(Mutex::new(Vec::new()));
    serve_first_requests(told.clone());
    assert_eq!(py.run_daemon(&config, &py.dict().unwrap()), Ok(0));
    let refused = "needs_spec: demo:BARE: docs/specs/BARE.md is not on main";
    assert_eq!(*told.lock().unwrap(), [refused, refused]);
}
