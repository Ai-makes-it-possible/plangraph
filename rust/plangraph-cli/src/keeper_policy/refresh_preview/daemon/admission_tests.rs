//! Drive the installed refresh control: what a timer reads before and while it applies.
use super::super::test_support;
use super::*;

/// The status names its generation, and a scheduled apply that meets a running refresh is pending.
#[test]
fn a_running_refresh_takes_the_scheduled_apply_as_pending() {
    let Some(py) = test_support::interpreter_for(
        module_path!(),
        "a_running_refresh_takes_the_scheduled_apply_as_pending",
    ) else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let module = |name| py.module(name).unwrap();
    let mock = module("unittest.mock").attr("Mock").unwrap();
    let store = module("plangraph.keeper.store")
        .attr("Store")
        .unwrap()
        .call(
            &[&mock.call(&[], &[]).unwrap()],
            &[("ctx", &py.dict().unwrap())],
        )
        .unwrap();
    let config = module("plangraph.keeper.config")
        .method(
            "Config",
            &[
                &py.json(&json!({"repos": {}})).unwrap(),
                &py.text(root.path().to_str().unwrap()).unwrap(),
            ],
        )
        .unwrap();
    let lock = module("plangraph.keeper.timing")
        .method("KeeperLock", &[])
        .unwrap();
    let server = module("types")
        .attr("SimpleNamespace")
        .unwrap()
        .call(
            &[],
            &[("store", &store), ("config", &config), ("lock", &lock)],
        )
        .unwrap();
    let refresh = module("plangraph.keeper.api_routes")
        .method("MergeRefresh", &[&server])
        .unwrap();
    server.set("merge_refresh", &refresh).unwrap();
    let settings = py
        .json(&json!({"config": root.path().join("keeper.json"),
                      "cursor_state": root.path().join("state/cursor.json")}))
        .unwrap();
    py.daemon_ready(&settings)
        .unwrap()
        .call(&[&server], &[])
        .unwrap();
    let control = |action: Value| -> Value {
        refresh
            .method("control", &[&py.json(&action).unwrap()])
            .unwrap()
            .decode_json()
            .unwrap()
    };
    assert_eq!(
        control(json!("status")),
        json!({"scan": "idle", "generation": 0})
    );
    refresh.set("state", &py.text("running").unwrap()).unwrap();
    refresh.set("_generation", &py.int(5).unwrap()).unwrap();
    assert_eq!(
        control(json!("status")),
        json!({"scan": "running", "generation": 5})
    );
    assert_eq!(
        control(json!({"apply": true, "scheduled": true})),
        json!({"scan": "pending", "phase": "refresh", "reason": "merge_index_running",
               "generation": 5, "apply_started": false})
    );
    refresh.set("state", &py.text("failed").unwrap()).unwrap();
    let failed = control(json!("status"));
    assert_eq!(
        (&failed["scan"], &failed["phase"], &failed["generation"]),
        (&json!("failed"), &json!("refresh"), &json!(5)),
        "{failed}"
    );
    assert!(failed["reason"].is_string());
    assert!(!lock.method("_is_owned", &[]).unwrap().truth().unwrap());
}
