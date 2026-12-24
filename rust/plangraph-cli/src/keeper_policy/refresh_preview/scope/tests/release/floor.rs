//! An automatic close whose second landing read would give an older date.
use super::{json, Object, Python};

/// The pair gate gets the rows the accepted proof's merge time allows, not the topic date's.
pub(super) fn exercise<'py>(
    py: &'py Python,
    principal: &Object<'py>,
) -> crate::keeper_policy::refresh_preview::Result<()> {
    py.bind_delivery_gate()?;
    let builtins = py.module("builtins")?;
    let (none, no) = (builtins.attr("None")?, builtins.attr("False")?);
    let mock = py.module("unittest.mock")?.attr("Mock")?;
    let without = |value: &Object<'py>| mock.call(&[], &[("return_value", value)]);
    let space = py.module("types")?.attr("SimpleNamespace")?;
    let merge = "a".repeat(40);
    let store = py
        .module("plangraph.keeper.store")?
        .method("Store", &[&mock.call(&[], &[])?])?;
    let item = py.json(&json!({
        "key":"demo:LIVE", "project":"demo", "state":"open", "epoch":1, "review_tier":"none",
        "claimed_by":null, "done_criteria":"Live: check.", "note":""
    }))?;
    let git = space.call(
        &[],
        &[
            ("repo_path", &without(&py.text("/nonexistent")?)?),
            ("repo_ref", &without(&py.text("main")?)?),
        ],
    )?;
    let row = |unit: &str, at: &str| {
        json!({"kind":"deploy", "verified":true, "epoch":1, "at":at,
               "ref":{"host":"one", "unit":unit, "is_active":"active"}})
    };
    let stale = row("pg-a.service", "2026-01-01T12:00:00Z");
    let fresh = row("pg-b.service", "2026-01-03T00:00:00Z");
    let changes = py.json(&json!([
        ["M", "deploy/systemd/pg-a.service"],
        ["M", "deploy/systemd/pg-b.service"]
    ]))?;
    let token = py.json(&json!([merge, [merge], {}]))?;
    for (name, value) in [
        ("_card_requires_non_anthropic_seats", no.owned()),
        ("_assert_unlocked", none.owned()),
        ("_auto_deploy_scan", py.arguments(&[&token, &changes])?),
        (
            "_merged_auto_proofs",
            py.json(&json!([{"head":merge, "merge_sha":merge, "pr":1,
                             "merged_at":"2026-01-02T00:00:00Z"}]))?,
        ),
        ("_with_merge_repo", item.owned()),
        ("_merge_project", py.text("demo")?),
        ("_adapter", git),
        (
            "_commit_landing",
            py.json(&json!(["", "", "2026-01-01T00:00:00Z"]))?,
        ),
        ("_named_merge_proof", none.owned()),
        ("_evidence", py.json(&json!([stale, fresh]))?),
        ("_frozen_release_coverage", py.dict()?),
        ("_landing_evidence", py.json(&json!({"flags":[]}))?),
    ] {
        store.set(name, &without(&value)?)?;
    }
    let answer = space.call(&[], &[("stdout", &py.text("[]")?)])?;
    let run = without(&answer)?;
    let waiver = py.module("plangraph.keeper.store_waiver")?;
    let sources = py.module("plangraph.keeper.context_sources")?;
    let subprocess = py.module("subprocess")?;
    let mut patched = Vec::new();
    for (module, name, value) in [
        (&waiver, "host_sync_deploy_ref", without(&none)?),
        (
            &sources,
            "plan_item_commits",
            without(&py.json(&json!(["c".repeat(40)]))?)?,
        ),
        (&subprocess, "run", run.owned()),
    ] {
        patched.push((module, name, module.attr(name)?));
        module.set(name, &value)?;
    }
    let report = store.method(
        "_auto_close_one",
        &[principal, &item, &no, &no, &py.int(1_800_000_000)?],
    );
    for (module, name, before) in patched {
        module.set(name, &before)?;
    }
    let report: serde_json::Value = report?.decode_json()?;
    assert_eq!(report["key"], "demo:LIVE", "{report}");
    let input = run
        .attr("call_args")?
        .attr("kwargs")?
        .method("__getitem__", &[&py.text("input")?])?;
    let request: serde_json::Value =
        serde_json::from_str(&py.decode(&input)?).map_err(|error| error.to_string())?;
    assert_eq!(request["rows"], json!([fresh["ref"]]));
    Ok(())
}
