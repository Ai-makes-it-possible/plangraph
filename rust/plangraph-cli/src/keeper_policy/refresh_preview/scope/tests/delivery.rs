//! Exercise spec and code landings through Keeper's frozen automatic close pass.
use super::{json, Object, Python};
use serde_json::Value;
mod trailers;
use trailers::{batch_landings, landings, plain_landing, Incident};

/// Refuse a spec PR on the initial pass and on a later pass after an item reopens.
pub(super) fn exercise_spec_only_landings(py: &Python) {
    exercise(py, None, false);
}

/// Drive the installed committed-reader watcher for the same two witnesses.
pub(in crate::keeper_policy::refresh_preview) fn exercise_watched_landings(py: &Python) {
    exercise(py, None, true);
}

/// Evaluate fixture Git history from the authenticated handler in each close mode.
fn exercise<'py>(py: &'py Python, incident: Option<(&str, Incident)>, watched: bool) {
    let repo = tempfile::tempdir().unwrap();
    landings(repo.path());
    let (mut spec_keys, code_keys) = batch_landings(repo.path());
    plain_landing(repo.path());
    if let Some((key, incident)) = incident {
        trailers::land_incident(repo.path(), key, incident);
    } else {
        // The frozen close below finds the proof for this lane only if the refresh computed it.
        trailers::leftover_lane(repo.path());
    }
    let repos = json!({"demo": repo.path(), "peer": repo.path(), "plangraph": repo.path()});
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let stub = |value: &Object<'py>| mock.call(&[], &[("return_value", value)]).unwrap();
    let builtins = py.module("builtins").unwrap();
    let none = builtins.attr("None").unwrap();
    let no = builtins.attr("False").unwrap();
    let git = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .method("GitAdapter", &[&py.json(&repos).unwrap()])
        .unwrap();
    let ctx = py.dict().unwrap();
    ctx.method("__setitem__", &[&py.text("git").unwrap(), &git])
        .unwrap();
    let store = py
        .module("plangraph.keeper.store")
        .unwrap()
        .attr("Store")
        .unwrap()
        .call(&[&mock.call(&[], &[]).unwrap()], &[("ctx", &ctx)])
        .unwrap();
    let item = |name: &str, state, epoch| {
        json!({
            "key":format!("demo:{name}"), "project":"demo", "state":state, "epoch":epoch,
            "kind":"lane", "review_tier":"none", "note":"no deploy needed: fixture"
        })
    };
    let spec = item("SPEC", "open", 1);
    let mut items = vec![
        item("CODE", "open", 1),
        item("MIXED", "open", 1),
        item("REOPENED", "done", 1),
        spec,
    ];
    let candidates = mock.call(&[], &[]).unwrap();
    let fresh = mock.call(&[], &[]).unwrap();
    store.set("_auto_merge_candidates", &candidates).unwrap();
    store.set("_get_or_refuse", &fresh).unwrap();
    let closed = stub(&py.json(&json!({"state":"done"})).unwrap());
    for (name, value) in [
        ("_check_principal", stub(&none)),
        ("_assert_unlocked", stub(&none)),
        ("_audit", stub(&none)),
        ("_card_requires_non_anthropic_seats", stub(&no)),
        ("_close_pending_reasons", builtins.attr("dict").unwrap()),
        ("_warm_landings", stub(&none)),
        ("_evidence", stub(&py.json(&json!([])).unwrap())),
        ("_landing_floor", stub(&none)),
        ("_deploy_pending_result", stub(&none)),
        ("_deploy_pending", stub(&py.json(&json!([])).unwrap())),
        (
            "_landing_evidence",
            stub(&py.json(&json!({"flags":{}})).unwrap()),
        ),
        ("_land_merged", closed.owned()),
    ] {
        store.set(name, &value).unwrap();
    }
    let server = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[("store", &store)])
        .unwrap();
    let config = py
        .module("plangraph.keeper.config")
        .unwrap()
        .method(
            "Config",
            &[
                &py.json(&json!({"repos":{
                    "demo": {"path":repo.path(), "allow_plain_merge_landing":true},
                    "peer": {"path":repo.path()},
                    "plangraph": {"path":repo.path(), "allow_plain_merge_landing":true}
                }}))
                .unwrap(),
                &py.text(repo.path().to_str().unwrap()).unwrap(),
            ],
        )
        .unwrap();
    server.set("config", &config).unwrap();
    let refresh = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .method("MergeRefresh", &[&server])
        .unwrap();
    server.set("merge_refresh", &refresh).unwrap();
    py.daemon_ready(&py.dict().unwrap())
        .unwrap()
        .call(&[&server], &[])
        .unwrap();
    let class = py
        .module("plangraph.keeper.api")
        .unwrap()
        .attr("KeeperHandler")
        .unwrap();
    let handler = builtins
        .attr("object")
        .unwrap()
        .method("__new__", &[&class])
        .unwrap();
    handler.set("server", &server).unwrap();
    let principal = py
        .module("plangraph.keeper.auth")
        .unwrap()
        .method(
            "Principal",
            &[
                &py.text("system").unwrap(),
                &py.text("system").unwrap(),
                &py.json(&json!([])).unwrap(),
                &none,
            ],
        )
        .unwrap();
    let pass = |items: &[Value], apply| -> Value {
        let project = py.text(items[0]["project"].as_str().unwrap()).unwrap();
        let live = items
            .iter()
            .filter(|item| item["state"] == "open")
            .collect::<Vec<_>>();
        candidates
            .set("return_value", &py.json(&live).unwrap())
            .unwrap();
        let rows = items
            .iter()
            .map(|item| (item["key"].as_str().unwrap(), item))
            .collect::<std::collections::BTreeMap<_, _>>();
        fresh
            .set(
                "side_effect",
                &py.json(&rows).unwrap().attr("__getitem__").unwrap(),
            )
            .unwrap();
        store
            .set("_deploy_inputs", &py.json(&rows).unwrap())
            .unwrap();
        let active = live
            .iter()
            .map(|item| [&item["key"], &item["project"]])
            .collect::<Vec<_>>();
        let index = py
            .module("plangraph.keeper.context_sources")
            .unwrap()
            .method("work_index", &[&git, &project])
            .unwrap();
        let warmed = py.dict().unwrap();
        warmed.method("__setitem__", &[&project, &index]).unwrap();
        store.set("_warmed", &warmed).unwrap();
        for field in ["_deploy_warm", "_lanes"] {
            store.set(field, &py.dict().unwrap()).unwrap();
        }
        super::super::super::observations::warm(
            py,
            &store,
            &git,
            &project,
            &index,
            &py.json(&active).unwrap(),
            &py.dict().unwrap(),
        )
        .unwrap();
        refresh.set("state", &py.text("ready").unwrap()).unwrap();
        refresh
            .set("expires_at", &py.int(i64::MAX).unwrap())
            .unwrap();
        handler
            .method(
                "_write",
                &[
                    &py.text("close_merged_auto").unwrap(),
                    &py.json(&json!({"apply":apply,"watch":watched})).unwrap(),
                    &principal,
                ],
            )
            .unwrap()
            .decode_json()
            .unwrap()
    };
    if watched {
        configure_watch(py, &server, &store, &none);
        let report = pass(&items, false);
        assert_eq!(
            report["would_close"].as_array().unwrap().len(),
            1,
            "{report}"
        );
        assert_eq!(report["would_close"][0]["key"], "demo:CODE");
        assert_eq!(report["would_close"][0]["prs"][0]["pr"], 3);
        assert_eq!(report["listed"][0]["key"], "demo:MIXED");
        assert_eq!(
            report["listed"][0]["reason"],
            "evidence_unverified: spec_only_landing"
        );
        closed.method("assert_not_called", &[]).unwrap();
        return;
    }
    if let Some((key, incident)) = incident {
        let mut candidate = item(key, "open", 1);
        if matches!(incident, Incident::Live) {
            candidate["done_criteria"] = json!("Live: verify the deployed behavior.");
        }
        for apply in [false, true] {
            let report = pass(&[candidate.clone()], apply);
            assert_eq!(report["closed"], json!([]), "{report}");
            assert_eq!(report["would_close"], json!([]), "{report}");
            assert_eq!(
                report["listed"][0]["key"],
                format!("demo:{key}"),
                "{report}"
            );
            assert!(
                report["listed"][0]["reason"]
                    .as_str()
                    .unwrap_or_default()
                    .contains(incident.reason()),
                "{report}"
            );
        }
        closed.method("assert_not_called", &[]).unwrap();
        return;
    }
    let listed = |key: &str| json!([{"key":key,"state":"open","reason":"evidence_unverified: spec_only_landing"}]);
    let preview = pass(&items, false);
    assert_eq!(
        preview["listed"],
        json!([listed("demo:MIXED")[0], listed("demo:SPEC")[0]]),
        "{preview}"
    );
    let report = pass(&items, true);
    assert_eq!(report["closed"][0]["key"], "demo:CODE", "{report}");
    let mut named = report.clone();
    crate::keeper_policy::refresh_preview::python::lane_close::annotate(&mut named);
    assert_eq!(
        named["closed"][0]["lanes"][0]["class"], "superseded",
        "{named}"
    );
    let code_proofs = report["closed"][0]["prs"].as_array().unwrap();
    assert_eq!(code_proofs.len(), 1);
    assert_eq!(code_proofs[0]["pr"], 3);
    assert_eq!(report["closed"].as_array().unwrap().len(), 1, "{report}");
    assert_eq!(report["listed"], preview["listed"]);
    items = vec![item("REOPENED", "open", 2)];
    let reopened = pass(&items, true);
    assert_eq!(reopened["listed"], listed("demo:REOPENED"));
    assert_eq!(reopened["closed"], json!([]));
    assert_eq!(
        closed
            .attr("call_count")
            .unwrap()
            .decode_json::<u32>()
            .unwrap(),
        1
    );
    spec_keys.push("REFRESH".into());
    let batch = spec_keys
        .iter()
        .chain(&code_keys)
        .map(|key| item(key, "open", 1))
        .collect::<Vec<_>>();
    let report = pass(&batch, true);
    assert_eq!(
        report["closed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|close| close["key"].as_str().unwrap().to_owned())
            .collect::<std::collections::BTreeSet<_>>(),
        code_keys.iter().map(|key| format!("demo:{key}")).collect(),
        "{report}"
    );
    for key in &spec_keys {
        let expected = listed(&format!("demo:{key}"));
        assert!(
            report["listed"].as_array().unwrap().contains(&expected[0]),
            "{report}"
        );
    }
    for name in ["peer", "plangraph", "demo"] {
        let mut candidate = item("PLAIN", "open", 1);
        candidate["key"] = json!(format!("{name}:PLAIN"));
        candidate["project"] = json!(name);
        let report = pass(&[candidate], true);
        if name == "demo" {
            assert_eq!(report["closed"][0]["key"], "demo:PLAIN", "{report}");
            assert_eq!(
                report["closed"][0]["prs"][0]["plain_merge"], true,
                "{report}"
            );
        } else {
            assert_eq!(report["closed"], json!([]), "{report}");
            assert_eq!(
                report["listed"][0]["reason"], "evidence_unverified: merged_pr_missing",
                "{report}"
            );
        }
    }
    trailers::exercise_manual(py, repo.path(), &store, &handler, &fresh, &closed, &preview);
}

/// Give the watcher a committed view while retaining real frozen close evaluation.
fn configure_watch<'py>(
    py: &'py Python,
    server: &Object<'py>,
    store: &Object<'py>,
    none: &Object<'py>,
) {
    server
        .set("read_path", &py.text("configured").unwrap())
        .unwrap();
    server
        .set(
            "lock",
            &py.module("plangraph.keeper.timing")
                .unwrap()
                .method("KeeperLock", &[])
                .unwrap(),
        )
        .unwrap();
    for name in ["_watch_merged_open", "_add_decision_reconcile_rows"] {
        store.set(name, &py.select_page(none).unwrap()).unwrap();
    }
    let reader = py.module("copy").unwrap().method("copy", &[store]).unwrap();
    let context = py
        .module("contextlib")
        .unwrap()
        .method("nullcontext", &[&reader])
        .unwrap();
    let factory = py
        .module("unittest.mock")
        .unwrap()
        .attr("Mock")
        .unwrap()
        .call(&[], &[("return_value", &context)])
        .unwrap();
    server.set("read_store", &factory).unwrap();
}
