//! Apply the existing review policy to proved positive part-credit inputs.
use super::{call, refused, Object, Python, Request, Result};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// Construct the existing family-gate input from an authenticated and proved source.
fn source_principal<'py>(
    py: &'py Python,
    item: &Value,
    family: &str,
    run: &str,
) -> Result<Object<'py>> {
    py.module("plangraph.keeper.auth")?.attr("Principal")?.call(
        &[
            &py.text(run)?,
            &py.text("reviewer")?,
            &py.json(&json!([item["project"]]))?,
            &py.text(family)?,
        ],
        &[],
    )
}

/// Apply existing proof, family, coverage, and live-evidence rules before closing.
pub(super) fn apply_pass<'py>(
    py: &'py Python,
    store: &Object<'py>,
    dispatcher: &Object<'py>,
    request: &Request,
    item: &Object<'py>,
    model: &Value,
    now: &Object<'py>,
) -> Result<Option<Value>> {
    let key = py.text(&request.key)?;
    let Some(ctx) = call(store, "_ctx", &[item, now])? else {
        return Ok(None);
    };
    let advanced = model["review_tier"] == "high";
    let Some(non_anthropic) = call(store, "_card_requires_non_anthropic_seats", &[item])? else {
        return Ok(None);
    };
    if non_anthropic.truth()?
        && request
            .families
            .iter()
            .filter(|family| family.family != "anthropic")
            .count()
            < 2
    {
        refused(py, "coverage", "insufficient non-anthropic seat families")?;
        return Ok(None);
    }
    let auth = py.module("plangraph.keeper.auth")?;
    let mut events = Vec::new();
    for family in &request.families {
        let reviewer = source_principal(py, model, &family.family, &family.source_run_ids[0])?;
        if call(store, "_reviewer_family_ok", &[&reviewer, item, &ctx])?.is_none() {
            return Ok(None);
        }
        let canonical = auth.method("norm_family", &[&py.text(&family.family)?])?;
        events.push((reviewer, json!({"reviewer":family.source_run_ids[0],"family":canonical.decode_json::<Value>()?,
            "ok":true,"epoch":request.epoch,"round":request.round,"head":request.head,
            "seat_run":family.source_run_ids[0],"source_run_ids":family.source_run_ids,"delivery_id":family.delivery_id})));
    }
    let Some((final_reviewer, _)) = events.last() else {
        return Err("missing required reviewers".into());
    };
    let prior = py.json(
        &events[..events.len() - 1]
            .iter()
            .map(|(_, event)| event)
            .collect::<Vec<_>>(),
    )?;
    let need = py.int(if advanced { 2 } else { 1 })?;
    let sensitive = py.json(&advanced)?;
    // The legacy gate has keyword-only arguments. Preserve its refusal without changing it.
    if store
        .attr("_check_coverage")?
        .call_with_keywords_preserving(
            &[final_reviewer, item, &prior],
            &[("need", &need), ("sensitive", &sensitive), ("now", now)],
        )?
        .is_none()
    {
        return Ok(None);
    }
    let name = py.text("review_verdict")?;
    for (_, event) in &events {
        if call(
            store,
            "_append",
            &[dispatcher, &key, &name, &py.json(event)?, now],
        )?
        .is_none()
        {
            return Ok(None);
        }
    }
    let count = py.int(request.families.len() as _)?;
    let reason = py.text("split review passed")?;
    if call(
        store,
        "_pass",
        &[dispatcher, &key, &reason, item, now, &count],
    )?
    .is_none()
    {
        return Ok(None);
    }
    let runs: BTreeSet<_> = request
        .families
        .iter()
        .flat_map(|family| &family.source_run_ids)
        .collect();
    Ok(Some(
        json!({"head":request.head,"accepted_at":now.decode_json::<f64>()?,"seat_runs":runs}),
    ))
}
