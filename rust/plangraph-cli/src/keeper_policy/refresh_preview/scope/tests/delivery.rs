//! Exercise spec and code landings through Keeper's frozen automatic close pass.
use super::{json, Object, Python};
use serde_json::Value;
mod done_points;
pub(in crate::keeper_policy::refresh_preview) mod harness;
mod plain_until;
mod trailers;
use harness::Harness;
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
fn exercise(py: &Python, incident: Option<(&str, Incident)>, watched: bool) {
    let repo = tempfile::tempdir().unwrap();
    landings(repo.path());
    let (mut spec_keys, code_keys) = batch_landings(repo.path());
    plain_landing(repo.path());
    if let Some((key, incident)) = incident {
        trailers::land_incident(repo.path(), key, incident);
    }
    let repos = json!({
        "demo": {"path":repo.path(), "allow_plain_merge_landing":true},
        "peer": {"path":repo.path()},
        "plangraph": {"path":repo.path(), "allow_plain_merge_landing":true}
    });
    let harness = Harness::new(py, repo.path(), &repos, watched);
    let pass = |items: &[Value], apply| harness.pass(items, apply);
    let Harness {
        store,
        server,
        handler,
        fresh,
        closed,
        none,
        ..
    } = &harness;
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
    if watched {
        configure_watch(py, server, store, none);
        // Every scanned name has an index, as the daemon's scan leaves it.
        let report = harness.pass_after(&items, false, || {
            let warmed = store.attr("_warmed").unwrap();
            let demo = py.text("demo").unwrap();
            let index = warmed.method("__getitem__", &[&demo]).unwrap();
            for alias in ["peer", "plangraph"] {
                let alias = py.text(alias).unwrap();
                warmed.method("__setitem__", &[&alias, &index]).unwrap();
            }
        });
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
        // The route itself sends the alarm's input, with only the delivering landing.
        let sent = report["merged_open"]
            .as_array()
            .expect("merged_open is sent");
        assert_eq!(sent.len(), 1, "{report}");
        assert_eq!(sent[0]["key"], "demo:CODE");
        assert_eq!(sent[0]["pr"], 3);
        assert_eq!(report["merged_open_unread"], json!([]));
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
    trailers::exercise_manual(py, repo.path(), store, handler, fresh, closed, &preview);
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
