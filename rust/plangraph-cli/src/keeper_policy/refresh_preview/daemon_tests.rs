use super::*;

/// An empty ledger is initialized by the scheduled Keeper path without an operator seed.
pub(in crate::keeper_policy) fn assert_automatic_cursor_bootstrap<'py>(py: &'py Python) {
    let directory = tempfile::tempdir().unwrap();
    let settings = Settings {
        config: directory.path().join("keeper.json"),
        cursor_state: directory.path().join("cursor.json"),
    };
    let server = py.module("builtins").unwrap().attr("None").unwrap();
    let report = run_pass(
        py,
        &server,
        &settings,
        Request {
            apply: false,
            require_seats: None,
            full: false,
            since: BTreeMap::new(),
        },
    );
    assert_eq!(report.unwrap_err(), "cannot read Keeper config");

    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(directory.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    git(&["commit", "--allow-empty", "-qm", "last processed merge"]);
    let seed_sha = git(&["rev-parse", "HEAD"]);
    git(&["commit", "--allow-empty", "-qm", "pending merge"]);
    let tip = git(&["rev-parse", "HEAD"]);
    let row = py
        .json(&json!({"proofs": json!([
        {"prs": [{"head": tip, "merge_sha": seed_sha}]},
        {"prs": [{"merge_sha": "not an object id"}]},
    ]).to_string()}))
        .unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let with_result = |value: &Object<'py>| mock.call(&[], &[("return_value", value)]).unwrap();
    let cursor = mock.call(&[], &[]).unwrap();
    cursor.set("fetchone", &with_result(&row)).unwrap();
    let connection = mock.call(&[], &[]).unwrap();
    let execute = with_result(&cursor);
    connection.set("execute", &execute).unwrap();
    let store = mock.call(&[], &[]).unwrap();
    store.set("conn", &connection).unwrap();
    let context = py
        .module("contextlib")
        .unwrap()
        .method("nullcontext", &[&store])
        .unwrap();
    let server = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[("read_store", &with_result(&context))])
        .unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let session = Session {
        py,
        server,
        refresh: none.owned(),
        none,
        no: py.module("builtins").unwrap().attr("False").unwrap(),
    };
    let recorded = seed::recorded_merges(&session).unwrap();
    let selection = crate::keeper_policy::merge_scope::bootstrap_cursor(
        directory.path(),
        &tip,
        &recorded,
        std::time::Instant::now() + std::time::Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(selection, seed_sha);
    let count = execute
        .attr("call_count")
        .unwrap()
        .decode_json::<usize>()
        .unwrap();
    assert_eq!(count, 1);
}
