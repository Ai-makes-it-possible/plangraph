//! Exercise trailer-derived router closes through the authenticated handler.
use crate::keeper_policy::refresh_preview::{Object, Python};
use serde_json::Value;
use std::{fs, path::Path};

/// Exercise both router proof classes through close-merged preview and apply.
pub(in super::super) fn exercise_manual<'py>(
    py: &'py Python,
    repo: &Path,
    store: &Object<'py>,
    handler: &Object<'py>,
    fresh: &Object<'py>,
    closed: &Object<'py>,
    preview: &Value,
) {
    use serde_json::{json, Value};
    let decisions = repo.join("decisions.md");
    let code = preview["would_close"][0]["prs"][0]["head"]
        .as_str()
        .unwrap();
    let mixed = git_sha(repo, "HEAD~5^2");
    let spec = git_sha(repo, "HEAD~6^2");
    fs::write(&decisions, format!(
        "| ID | PROJECT | DECISION | BY | DATE |\n\
         | D-6000 | demo | Waiver: merged-without-witnesses; Waives-seats: demo:CODE demo:MIXED; Cutoff: 2099-01-01T00:00:00Z | OPERATOR | 2099-01-02 |\n\
         | D-6001 | demo | GO {code} | ROUTER | 2099-01-02 |\n\
         | D-6002 | demo | GO {mixed} | ROUTER | 2099-01-02 |\n\
         | D-6003 | demo | GO demo PR #2 GO-HEAD {mixed} demo:MIXED | ROUTER | 2099-01-02 |\n\
         | D-6004 | demo | GO demo PR #3 GO-HEAD {mixed} demo:MIXED | ROUTER | 2099-01-02 |\n\
         | D-6005 | demo | GO demo PR #2 GO-HEAD {mixed} demo:OTHER | ROUTER | 2099-01-02 |\n\
         | D-6006 | demo | GO demo PR #1 GO-HEAD {spec} demo:SPEC | ROUTER | 2099-01-02 |\n"
    )).unwrap();
    let adapter = py
        .module("plangraph.keeper.evidence_decisions")
        .unwrap()
        .method(
            "DecisionsAdapter",
            &[&py.text(decisions.to_str().unwrap()).unwrap()],
        )
        .unwrap();
    let ctx = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[("decisions", &adapter)])
        .unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let stub = |value: &Object<'py>| mock.call(&[], &[("return_value", value)]).unwrap();
    let builtins = py.module("builtins").unwrap();
    let none = builtins.attr("None").unwrap();
    let verified = py
        .module("plangraph.keeper.evidence_types")
        .unwrap()
        .method(
            "Result",
            &[
                &builtins.attr("True").unwrap(),
                &py.text("fixture").unwrap(),
            ],
        )
        .unwrap();
    for (name, value) in [
        ("resolve_key", builtins.attr("str").unwrap()),
        ("_verify_evidence", stub(&verified)),
        ("_ctx", stub(&ctx)),
        ("_with_merge_repo", builtins.attr("dict").unwrap()),
        (
            "_merged_go_scope",
            stub(&py.json(&json!([[], null])).unwrap()),
        ),
        (
            "_seats_or_flag",
            stub(&py.json(&json!([[], [], null])).unwrap()),
        ),
    ] {
        store.set(name, &value).unwrap();
    }
    let cursor = stub(&none);
    cursor.set("fetchone", &stub(&none)).unwrap();
    store
        .attr("conn")
        .unwrap()
        .set("execute", &stub(&cursor))
        .unwrap();
    let router = py
        .module("plangraph.keeper.auth")
        .unwrap()
        .method(
            "Principal",
            &[
                &py.text("router").unwrap(),
                &py.text("router").unwrap(),
                &py.json(&json!([])).unwrap(),
                &none,
            ],
        )
        .unwrap();
    let before = closed
        .attr("call_count")
        .unwrap()
        .decode_json::<usize>()
        .unwrap();
    for (key, decision, waiver, permitted) in [
        ("demo:MIXED", "D-6002", false, false),
        ("demo:MIXED", "D-6000", true, false),
        ("demo:CODE", "D-6001", false, true),
        ("demo:CODE", "D-6000", true, true),
        ("demo:MIXED", "D-6003", false, true),
        ("demo:MIXED", "D-6004", false, false),
        ("demo:MIXED", "D-6005", false, false),
        ("demo:SPEC", "D-6006", false, true),
    ] {
        let row = json!({"key":key,"project":"demo","state":"in_review","epoch":1,
            "kind":"lane","review_tier":"standard","note":"no deploy needed: fixture"});
        let mut pinned = row.clone();
        pinned["_close_head"] = json!(git_sha(repo, "main"));
        store
            .set(
                "_manual_deploy_scan",
                &stub(&py.json(&json!([pinned, null, []])).unwrap()),
            )
            .unwrap();
        for apply in [false, true] {
            let body = py
                .json(&json!({
                    "key":key,"decision_id":decision,
                    "dry_run":!apply,"apply":apply,"from_open":false,
                    "waive_seats":if waiver {Some("D-6000")} else {None}
                }))
                .unwrap();
            let fresh_rows = py.json(&json!([row, row])).unwrap();
            if decision == "D-6003" {
                fresh.set("side_effect", &fresh_rows).unwrap();
                assert_resolver_refusal(py, handler, &body, &router);
            }
            fresh.set("side_effect", &fresh_rows).unwrap();
            let reply = handler
                .attr("_write")
                .unwrap()
                .call_preserving_error(&[&py.text("close_merged").unwrap(), &body, &router], || {
                    Ok(())
                })
                .unwrap();
            if !permitted {
                assert!(reply.is_none());
                let error = py.exception_summary().unwrap();
                let expected = if waiver {
                    "spec_only_landing"
                } else {
                    "merged_on_default_missing"
                };
                assert!(error.contains(expected), "{error}");
            } else {
                let reply: Value = reply
                    .unwrap_or_else(|| {
                        panic!(
                            "manual close apply={apply} decision={decision}: {}",
                            py.exception_summary().unwrap()
                        )
                    })
                    .decode_json()
                    .unwrap();
                assert_eq!(
                    reply[if apply { "state" } else { "would_close" }],
                    if apply { json!("done") } else { json!(true) },
                    "{reply}"
                );
            }
        }
    }
    assert_eq!(
        closed
            .attr("call_count")
            .unwrap()
            .decode_json::<usize>()
            .unwrap(),
        before + 4
    );
    // The head a GO named is kept as a landing of its item, for the deploy floor.
    let pinned = py
        .arguments(&[
            &py.text("demo:CODE").unwrap(),
            &py.text(&git_sha(repo, "main")).unwrap(),
        ])
        .unwrap();
    let named = store
        .attr("_go_heads")
        .and_then(|heads| heads.method("__getitem__", &[&pinned]))
        .and_then(|heads| heads.method("__contains__", &[&py.text(code).unwrap()]))
        .and_then(|held| held.truth());
    assert!(named.unwrap(), "{code} is not remembered");
}

/// Preserve the original Keeper refusal from the independently bound PR resolver.
fn assert_resolver_refusal<'py>(
    py: &'py Python,
    handler: &Object<'py>,
    body: &Object<'py>,
    router: &Object<'py>,
) {
    py.module("unittest.mock")
        .and_then(|mocks| {
            let source = py.module("plangraph.keeper.context_sources")?;
            let refusal = py.module("plangraph.keeper.errors")?.method(
                "Refused",
                &[
                    &py.text("evidence_unverified")?,
                    &py.text("fixture_pr_refusal")?,
                ],
            )?;
            let resolver = mocks
                .attr("Mock")?
                .call(&[], &[("side_effect", &refusal)])?;
            let patch = mocks
                .attr("patch")?
                .method("object", &[&source, &py.text("pr_merge_of")?, &resolver])?;
            py.with(&patch, |_| {
                let reply = handler
                    .attr("_write")?
                    .call_preserving_error(&[&py.text("close_merged")?, body, router], || Ok(()))?;
                assert!(reply.is_none());
                assert_eq!(
                    py.exception_summary()?,
                    "evidence_unverified: fixture_pr_refusal"
                );
                resolver.method("assert_called_once", &[])?;
                Ok(())
            })
        })
        .unwrap();
}

/// Read an exact object ID in the temporary Git fixture.
fn git_sha(repo: &Path, revision: &str) -> String {
    let out = pg_worker_core::git_test_support::command(repo)
        .args(["rev-parse", revision])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}
