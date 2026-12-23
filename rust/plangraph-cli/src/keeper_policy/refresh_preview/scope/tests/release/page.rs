//! A close page whose policy run fails for one item.
use super::{json, Object, Python};

/// The failing item is listed with its refusal and the page goes on with the next one.
pub(super) fn exercise<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
) -> crate::keeper_policy::refresh_preview::Result<()> {
    let builtins = py.module("builtins")?;
    let (none, yes, no) = (
        builtins.attr("None")?,
        builtins.attr("True")?,
        builtins.attr("False")?,
    );
    let mock = py.module("unittest.mock")?.attr("Mock")?;
    let without = |value: &Object<'py>| mock.call(&[], &[("return_value", value)]);
    let merge = "a".repeat(40);
    let item = |key: &str| {
        json!({"key": key, "project": "demo", "state": "open", "epoch": 1, "review_tier": "none",
               "claimed_by": null, "done_criteria": "Live: check.", "note": ""})
    };
    let items = py.json(&json!([item("demo:FAILS"), item("demo:NEXT")]))?;
    let index = py.json(&json!({"demo": {
        "commits": {"demo:FAILS": [{"sha": merge}], "demo:NEXT": [{"sha": merge}]},
        "prs": {}, "branches": []}}))?;
    let git = py
        .module("types")?
        .attr("SimpleNamespace")?
        .call(&[], &[("repo_path", &without(&py.text("/nonexistent")?)?)])?;
    store.set("_warmed", &index)?;
    for (name, value) in [
        ("_auto_merge_candidates", items),
        (
            "_merge_repository",
            py.arguments(&[&py.text("demo")?, &none])?,
        ),
        ("_warm", yes.owned()),
        ("_scan_projects", py.json(&json!(["demo"]))?),
        ("_adapter", git),
        ("_evidence", py.json(&json!([]))?),
        ("_live_status", none.owned()),
    ] {
        store.set(name, &without(&value)?)?;
    }
    store.delete("_deploy_pending")?;
    let token = py.json(&json!([merge, [merge], {}]))?;
    let shipped = py.json(&json!([["M", "deploy/systemd/pg-feeder.service"]]))?;
    let scans = py.module("builtins")?.method("list", &[])?;
    for changes in [&shipped, &py.json(&json!([]))?] {
        scans.method("append", &[&py.arguments(&[&token, changes])?])?;
    }
    store.set(
        "_auto_deploy_scan",
        &mock.call(&[], &[("side_effect", &scans)])?,
    )?;
    let environ = py.module("os")?.attr("environ")?;
    let binary = py.text("PG_KEEPER_POLICY_BIN")?;
    environ.method("__setitem__", &[&binary, &py.text("/bin/false")?])?;
    let report = store.method(
        "_close_merged_auto",
        &[
            principal,
            &py.text("demo")?,
            &no,
            &no,
            &py.int(1_800_000_000)?,
            &no,
            &yes,
            &none,
            &none,
        ],
    )?;
    environ.method("pop", &[&binary])?;
    let report: serde_json::Value = report.decode_json()?;
    assert_eq!(
        report["listed"],
        json!([{"key": "demo:FAILS", "state": "open",
                "reason": "evidence_unverified: deploy_policy_failed: CalledProcessError"}])
    );
    assert_eq!(report["would_close"][0]["key"], "demo:NEXT", "{report}");
    Ok(())
}
