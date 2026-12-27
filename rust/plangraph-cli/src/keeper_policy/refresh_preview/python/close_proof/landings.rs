//! Read Store landings, including trailer-bearing direct commits on the default branch.
use super::*;
use crate::deploy_manifest::stamp::object_id;
use crate::keeper_policy::refresh_preview::close_proof::LegacyLanding;
use serde_json::json;

pub(in super::super) static MERGED: super::super::MethodDef =
    method(c"native_direct_landings", merged);

/// Extend the automatic builder on the view selected by the delivery gate.
unsafe extern "C" fn merged(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if let Some(proofs) = original.forward_preserving_error(&args, || Ok(()))? {
            return Ok(Some(proofs));
        }
        let (kind, error, _) = py.take_exception()?;
        let refused = py.module("plangraph.keeper.errors")?.attr("Refused")?;
        if kind.value == refused.value
            && py.decode(&error.attr("code")?)? == "evidence_unverified"
            && py.decode(&error.attr("msg")?)? == "merged_pr_missing"
        {
            let store = args.tuple_at(0)?;
            let pin = args.tuple_at(1)?;
            if let Ok(Some(rows)) = direct_proofs(py, &store, &pin) {
                return py.json(&rows).map(Some);
            }
            py.clear_exception();
        }
        unsafe { (py.0.set_exception)(kind.value, error.value) };
        Ok(None)
    })
}

/// Find the Store's merged heads, including any that have no chain record yet.
pub(super) fn legacy_landing(
    py: &Python,
    view: &Object<'_>,
    item: &Object<'_>,
) -> Result<Option<LegacyLanding>> {
    let Some(pin) = view
        .attr("_pin_close")?
        .call_preserving_error(&[item], || Ok(()))?
    else {
        let reason = py.exception_summary()?;
        return Err(format!("cannot pin the older landing lookup: {reason}"));
    };
    let Some(proofs) = view
        .attr("_merged_auto_proofs")?
        .call_preserving_error(&[&pin], || Ok(()))?
    else {
        let reason = py.exception_summary()?;
        if reason == "evidence_unverified: merged_on_default_missing" {
            return Ok(None);
        }
        return Err(format!("cannot look up older landings: {reason}"));
    };
    let rows: Vec<Value> = proofs.decode_json()?;
    let Some(merges) = rows
        .iter()
        .map(|proof| proof["merge_sha"].as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
    else {
        return Err("older landing lookup returned an unreadable merge".into());
    };
    if merges.is_empty() {
        return Ok(None);
    }
    let now = view.method("now", &[])?;
    let required = py.module("builtins")?.attr("True")?;
    let reviewed = match view
        .attr("_auto_seats")?
        .call_preserving_error(&[&pin, &proofs, &now, &required], || Ok(()))?
    {
        Some(seats) => seats.tuple_at(0)?.truth()?,
        None => {
            py.clear_exception();
            false
        }
    };
    Ok(Some(LegacyLanding { merges, reviewed }))
}

/// Preserve direct commits found by the same default-branch trailer and lane reader.
fn direct_proofs(py: &Python, view: &Object<'_>, pin: &Object<'_>) -> Result<Option<Vec<Value>>> {
    let Some(rows) = view
        .attr("_merged_work_commits")?
        .call_preserving_error(&[pin], || Ok(()))?
    else {
        py.clear_exception();
        return Ok(None);
    };
    let rows: Vec<Value> = rows.decode_json()?;
    let project = view.method("_merge_project", &[pin])?;
    let mut proofs: Vec<Value> = Vec::new();
    let mut has_direct = false;
    for row in rows {
        let fields = view.method("_commit_landing", &[&project, &py.json(&row)?])?;
        let fields: Vec<Value> = fields.decode_json()?;
        let [pr, head, date, sha] = fields.as_slice() else {
            return Ok(None);
        };
        let direct = sha.is_null() && pr.is_null() && row["merge"].is_null() && &row["sha"] == head;
        let sha = if direct { head } else { sha };
        if !sha.as_str().is_some_and(object_id) || !head.as_str().is_some_and(object_id) {
            return Ok(None);
        }
        let lane: Option<String> = if pr.is_null() && !direct {
            let decision = view.method(
                "_lane_merge_decision",
                &[pin, &py.json(&row["merge"]["subject"])?, &py.json(sha)?],
            )?;
            let Some(decision) = decision.decode_json()? else {
                return Ok(None);
            };
            Some(decision)
        } else {
            None
        };
        has_direct |= direct;
        if !proofs.iter().any(|proof| &proof["head"] == head) {
            let mut proof = json!({"pr": pr, "head": head, "decision_id": lane, "merge_sha": sha, "merged_at": date});
            if lane.is_some() {
                proof["lane_merge"] = json!(true);
            }
            proofs.push(proof);
        }
    }
    Ok(has_direct.then_some(proofs))
}
