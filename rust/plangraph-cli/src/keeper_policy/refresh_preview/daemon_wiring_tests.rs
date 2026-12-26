//! What only the running daemon binds, and what one of its passes reports.
use super::{constant_mock, test_interpreter, Fixture};
use crate::keeper_policy::refresh_preview::python::lane_close;
use serde_json::json;

#[test]
fn a_pass_names_the_lanes_of_its_keys_and_drops_the_rest() {
    let Some(py) = test_interpreter(
        module_path!(),
        "a_pass_names_the_lanes_of_its_keys_and_drops_the_rest",
    ) else {
        return;
    };
    let fixture = Fixture::new(&py, false);
    let lanes = vec![json!({"ref":"lane/new","class":"merged"})];
    lane_close::record("demo:NEW".into(), lanes.clone());
    lane_close::record("demo:STALE".into(), lanes.clone());
    let report = fixture.pass();
    assert_eq!(
        report["closed_lanes"],
        json!({"demo:NEW": lanes}),
        "{report}"
    );
    let mut later = json!({"closed":["demo:STALE"]});
    lane_close::annotate(&mut later);
    assert_eq!(later, json!({"closed":["demo:STALE"]}));
}

/// The close tests bind these verbs themselves, so the daemon's own binding is checked here.
#[test]
fn the_ready_callback_binds_both_decision_close_routes() {
    let Some(py) = test_interpreter(
        module_path!(),
        "the_ready_callback_binds_both_decision_close_routes",
    ) else {
        return;
    };
    let namespace = || {
        let types = py.module("types").unwrap();
        types.method("SimpleNamespace", &[]).unwrap()
    };
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let (server, store) = (namespace(), namespace());
    let close = constant_mock(&py, &none);
    store.set("close_on_decision", &close).unwrap();
    store
        .set("_require_role", &constant_mock(&py, &none))
        .unwrap();
    server.set("store", &store).unwrap();
    server
        .set("read_store", &constant_mock(&py, &none))
        .unwrap();
    let routes = py.module("plangraph.keeper.api_routes").unwrap();
    let refresh = routes.method("MergeRefresh", &[&server]).unwrap();
    server.set("merge_refresh", &refresh).unwrap();
    py.daemon_ready(&py.dict().unwrap())
        .unwrap()
        .call(&[&server], &[])
        .unwrap();
    let same = py.module("operator").unwrap();
    let bound = store.attr("close_on_decision").unwrap();
    assert!(!same
        .method("is_", &[&bound, &close])
        .unwrap()
        .truth()
        .unwrap());
    assert!(routes
        .attr("_native_decision_sync")
        .unwrap()
        .truth()
        .unwrap());
}
