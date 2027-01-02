pub(in crate::keeper_policy::refresh_preview) mod delivery;
mod release;
mod trace;
mod warming;
use super::*;
use crate::keeper_policy::refresh_preview::{daemon::test_support::interpreter_with, Python};

/// Reuse a landing diff across passes through the pinned-index warming path.
#[test]
fn closing_pass_reuses_complete_landing_diffs() {
    let Some(py) = interpreter_with(
        module_path!(),
        "closing_pass_reuses_complete_landing_diffs",
        |_| {},
    ) else {
        return;
    };
    warming::exercise_landing_diff_reuse(&py);
}

/// Install the same combination of native Store hooks as the Keeper daemon.
#[test]
fn deployment_and_spec_prerequisites_share_original_store_signatures() {
    let Some(py) = interpreter_with(
        module_path!(),
        "deployment_and_spec_prerequisites_share_original_store_signatures",
        |_| {},
    ) else {
        return;
    };
    let class = py
        .module("plangraph.keeper.store")
        .unwrap()
        .attr("Store")
        .unwrap();
    let store = class.attr("__new__").unwrap().call(&[&class], &[]).unwrap();
    py.bind_deployment().unwrap();
    py.bind_spec_prerequisites(&store).unwrap();
}

/// Exercise the scope, observation and daemon adapters in a single Keeper interpreter.
#[test]
fn scoped_preview_pages_only_current_eligible_keys_and_reuses_prefetch() {
    let Some(py) = interpreter_with(
        module_path!(),
        "scoped_preview_pages_only_current_eligible_keys_and_reuses_prefetch",
        |child| {
            let policy = crate::test_python::cargo_binary("plangraph")
                .expect("build the checkout's plangraph binary for the Keeper GO proof fixture");
            child.env("PG_KEEPER_POLICY_BIN", std::path::absolute(policy).unwrap());
        },
    ) else {
        return;
    };
    let builtins = py.module("builtins").unwrap();
    let none = builtins.attr("None").unwrap();
    let yes = builtins.attr("True").unwrap();
    let no = builtins.attr("False").unwrap();
    let namespace = py.module("types").unwrap().attr("SimpleNamespace").unwrap();
    let session = Session {
        py: &py,
        server: namespace.call(&[], &[]).unwrap(),
        refresh: namespace.call(&[], &[]).unwrap(),
        none,
        no,
    };
    let view = py.check_spec_prerequisite_install(&namespace).unwrap();
    let mut scope = Selection {
        keys: (0..28).map(|n| format!("demo:{n:02}")).collect(),
        pins: BTreeMap::new(),
        candidate_ms: 0,
        fetch_ms: 0,
        memory: Default::default(),
    };
    scope
        .keys
        .extend(["demo:GOAL", "demo:OPERATOR", "peer:LANE"].map(str::to_owned));
    let rows = py.dict().unwrap();
    let json_module = py.module("json").unwrap();
    for key in scope
        .keys
        .iter()
        .chain(["demo:UNRELATED".to_owned()].iter())
    {
        let mut row = json!({"key": key, "kind": "lane", "project": "demo", "state": "open"});
        match key.as_str() {
            "demo:GOAL" => row["kind"] = json!("goal"),
            "demo:OPERATOR" => row["kind"] = json!("operator_task"),
            "peer:LANE" => row["project"] = json!("peer"),
            _ => {}
        }
        if key == "demo:27" {
            row["state"] = json!("done");
        }
        let row = json_module
            .method("loads", &[&py.text(&row.to_string()).unwrap()])
            .unwrap();
        rows.method("__setitem__", &[&py.text(key).unwrap(), &row])
            .unwrap();
    }
    scope.keys.insert("demo:DELETED".into());
    view.set("_item", &rows.attr("get").unwrap()).unwrap();
    view.set(
        "AUTO_STATES",
        &json_module
            .method("loads", &[&py.text("[\"open\"]").unwrap()])
            .unwrap(),
    )
    .unwrap();
    let project = py.text("demo").unwrap();
    let get = |project, after| {
        scope.bind_page(&session, &view, project, after).unwrap();
        let page = view
            .method(
                "_auto_merge_candidates",
                &[project, after, &py.int(25).unwrap()],
            )
            .unwrap();
        page.decode_json::<Vec<serde_json::Value>>().unwrap()
    };
    assert_eq!(get(&project, &session.none).len(), PAGE_SIZE + 1);
    let after = py.text("demo:24").unwrap();
    let keys = |rows: Vec<serde_json::Value>| {
        rows.iter()
            .map(|row| row["key"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(keys(get(&project, &after)), ["demo:25", "demo:26"]);
    assert_eq!(
        keys(get(&session.none, &after)),
        ["demo:25", "demo:26", "peer:LANE"]
    );
    assert_eq!(
        keys(get(&py.text("peer").unwrap(), &session.none)),
        ["peer:LANE"]
    );

    let observed = py.dict().unwrap();
    observed.method("__setitem__", &[&project, &yes]).unwrap();
    let fallback = py.select_page(&session.no).unwrap();
    let callback = py.cached_fetch(&fallback, &observed).unwrap();
    assert!(callback
        .call(&[&session.none, &project], &[])
        .unwrap()
        .truth()
        .unwrap());
    assert!(!callback
        .call(&[&session.none, &py.text("peer").unwrap()], &[])
        .unwrap()
        .truth()
        .unwrap());

    let sha = py.text("commit").unwrap();
    let reference = py.text("origin/main").unwrap();
    let identity = py.arguments(&[&project, &sha, &reference]).unwrap();
    observed.method("__setitem__", &[&identity, &yes]).unwrap();
    let callback = py.batch_lookup(&fallback, &observed).unwrap();
    assert!(callback
        .call(&[&project, &sha, &reference], &[])
        .unwrap()
        .truth()
        .unwrap());
    assert!(!callback
        .call(&[&project, &sha, &py.text("origin/other").unwrap()], &[])
        .unwrap()
        .truth()
        .unwrap());
    let scan = namespace.call(&[], &[]).unwrap();
    exercise_batch_observations(&py, &scan);
    prepare_and_settle_real_refs(&py, &session, &namespace.call(&[], &[]).unwrap());
    release::exercise_host_sync_close(&py);
    release::exercise_legacy_frozen_close(&py);
    delivery::exercise_spec_only_landings(&py);
    super::super::python::part_note::exercise_missing_points(&py);
    super::super::python::review_return::exercise_return_verb(&py);
    trace::exercise_caught_worker_trace(&py);
    super::super::writer_tests::exercise_native_control(&py);
    super::super::python::budget_test::exercise_cold_scheduled_refresh(&py);
    warming::repository_reads_are_shared_by_twenty_four_candidates(&py);
}

fn prepare_and_settle_real_refs(py: &Python, session: &Session<'_>, scan: &Object<'_>) {
    let root = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(root.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    git(&["commit", "--allow-empty", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    git(&[
        "commit",
        "--allow-empty",
        "-qm",
        "work\n\nPlan-Item: demo:NEW",
    ]);
    let tip = git(&["rev-parse", "HEAD"]);
    let config = py
        .json(&json!({"demo": root.path(), "alias": root.path()}))
        .unwrap();
    let adapter = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .method("GitAdapter", &[&config])
        .unwrap();
    scan.set("_adapter", &py.select_page(&adapter).unwrap())
        .unwrap();
    let rows = py
        .json(&json!({"demo:NEW": {}, "demo:WAIT": {}, "demo:UNRELATED": {}}))
        .unwrap();
    scan.set("_deploy_inputs", &rows).unwrap();
    let fetch = py
        .module("unittest.mock")
        .unwrap()
        .attr("Mock")
        .unwrap()
        .call(
            &[],
            &[(
                "return_value",
                &py.module("builtins").unwrap().attr("True").unwrap(),
            )],
        )
        .unwrap();
    scan.set("_refresh_merged_default_ref", &fetch).unwrap();
    let candidates = py
        .json(&json!([
            ["demo:NEW", "demo"],
            ["demo:WAIT", "demo"],
            ["demo:UNRELATED", "demo"]
        ]))
        .unwrap();
    session
        .refresh
        .set(
            "_read_candidates",
            &py.snapshot(&[&candidates, scan]).unwrap(),
        )
        .unwrap();
    let path = root.path().join("scope.json");
    let ledger = Ledger::read(&path).unwrap();
    let options = Options {
        project: "demo".into(),
        store: root.path().join("keeper.json"),
        python: None,
        cursors: BTreeMap::from([
            ("demo".into(), base.clone()),
            ("alias".into(), base.clone()),
            ("removed".into(), base),
        ]),
        retry_keys: BTreeSet::from(["demo:WAIT".into()]),
        full: false,
        cursor_state: None,
        bootstrap: false,
    };
    let mut selection = Selection::prepare(session, &options, Some(&ledger)).unwrap();
    assert_eq!(
        fetch
            .attr("call_count")
            .unwrap()
            .decode_json::<usize>()
            .unwrap(),
        1
    );
    let pinned = session.refresh.method("_read_candidates", &[]).unwrap();
    assert_eq!(
        pinned
            .tuple_at(0)
            .unwrap()
            .decode_json::<serde_json::Value>()
            .unwrap(),
        json!([["demo:NEW", "demo"], ["demo:WAIT", "demo"]])
    );
    assert_eq!(
        scan.attr("_deploy_inputs")
            .unwrap()
            .decode_json::<serde_json::Value>()
            .unwrap(),
        json!({"demo:NEW":{},"demo:WAIT":{}})
    );
    let bundle = py
        .json(&json!({"_warmed":{"demo":{"target":tip},"alias":{"target":tip}}}))
        .unwrap();
    session.refresh.set("_bundle", &bundle).unwrap();
    assert!(selection.retain_ready(session).unwrap().is_empty());
    selection
        .settle_applied(
            &ledger,
            &path,
            &BTreeSet::from(["demo:NEW".into()]),
            &BTreeSet::new(),
            false,
            |_| true,
        )
        .unwrap();
    let latest = Ledger::read(&path).unwrap();
    assert_eq!(latest.repositories()["alias"].tip, tip);
    assert_eq!(
        latest.repositories()["demo"].unresolved,
        BTreeSet::from(["demo:WAIT".into()])
    );
    session.server.set("store", scan).unwrap();
    let full = py
        .json(&json!({"_warmed":{
            "demo":{"target":tip,"commits":{"NEW":[]}},
            "alias":{"target":tip,"commits":{}}
        }}))
        .unwrap();
    settle_full(
        session,
        &full,
        &latest,
        &path,
        &BTreeSet::from(["demo:NEW".into(), "demo:HINT".into(), "demo:WAIT".into()]),
        &BTreeSet::new(),
    )
    .unwrap();
    let latest = Ledger::read(&path).unwrap();
    assert_eq!(
        latest.repositories()["demo"].unresolved,
        BTreeSet::from(["demo:HINT".into(), "demo:NEW".into(), "demo:WAIT".into()])
    );
    assert_eq!(
        latest.repositories()["alias"].unresolved,
        BTreeSet::from(["demo:HINT".into(), "demo:WAIT".into()])
    );
    git(&["commit", "--allow-empty", "-qm", "advance"]);
    let mut changed = Selection::prepare(
        session,
        &Options {
            cursors: BTreeMap::from([("demo".into(), tip)]),
            ..options
        },
        Some(&latest),
    )
    .unwrap();
    // The index is behind the branch: the repository is left out of this pass, by name.
    assert_eq!(changed.retain_ready(session).unwrap(), ["demo"]);
    assert!(changed.seeded_from(&latest).is_empty() && changed.keys.is_empty());
}

include!("tests/batch_observations.rs");
