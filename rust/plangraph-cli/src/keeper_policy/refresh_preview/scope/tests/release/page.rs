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
    let unshipped = py.json(&json!([]))?;
    let scans = || -> crate::keeper_policy::refresh_preview::Result<Object<'py>> {
        let scans = py.module("builtins")?.method("list", &[])?;
        for changes in [&shipped, &unshipped] {
            scans.method("append", &[&py.arguments(&[&token, changes])?])?;
        }
        Ok(scans)
    };
    store.set(
        "_auto_deploy_scan",
        &mock.call(&[], &[("side_effect", &scans()?)])?,
    )?;
    let environ = py.module("os")?.attr("environ")?;
    let binary = py.text("PG_KEEPER_POLICY_BIN")?;
    let earlier = environ.method("get", &[&binary])?;
    environ.method("__setitem__", &[&binary, &py.text("/bin/false")?])?;
    // Once with no release coverage, where the pair gate fails; once with coverage for the
    // first item, where the release proof fails before it.
    py.bind_delivery_gate()?;
    let warm = py.json(&json!({"one": ["b".repeat(40), [merge], []]}))?;
    let cold = py.dict()?;
    let coverage = py.module("builtins")?.method("list", &[])?;
    for receipts in [&warm, &cold] {
        coverage.method("append", &[receipts])?;
    }
    for receipts in [None, Some(&coverage)] {
        if let Some(receipts) = receipts {
            store.set(
                "_frozen_release_coverage",
                &mock.call(&[], &[("side_effect", receipts)])?,
            )?;
            store.set(
                "_auto_deploy_scan",
                &mock.call(&[], &[("side_effect", &scans()?)])?,
            )?;
        }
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
        let report: serde_json::Value = report.decode_json()?;
        assert_eq!(
            report["listed"],
            json!([{"key": "demo:FAILS", "state": "open",
                    "reason": "evidence_unverified: deploy_policy_failed: CalledProcessError"}])
        );
        assert_eq!(report["would_close"][0]["key"], "demo:NEXT", "{report}");
    }
    if earlier.truth()? {
        environ.method("__setitem__", &[&binary, &earlier])?;
    } else {
        environ.method("pop", &[&binary])?;
    }
    Ok(())
}
