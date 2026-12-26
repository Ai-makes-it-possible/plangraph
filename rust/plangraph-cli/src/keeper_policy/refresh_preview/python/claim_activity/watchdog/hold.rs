//! Read epoch-bound holds from the protected decisions adapter.
use super::{seconds, Claim, Object, Python, Result};
use std::collections::BTreeMap;

/// Read the latest valid expiry. A malformed hold naming this claim fences release.
pub(super) fn expiry(py: &Python, adapter: &Object<'_>, claim: &Claim) -> Result<Option<i64>> {
    if !adapter.attr_or_none("_from_origin")?.truth()? {
        return Err("protected decision log is unavailable".into());
    }
    let Some(rows) = adapter
        .attr("_rows_strict")?
        .call_preserving_error(&[], || Ok(()))?
    else {
        py.clear_exception();
        return Err("protected decision log is unreadable".into());
    };
    let module = py.module("plangraph.keeper.evidence_decisions")?;
    let retired: BTreeMap<String, String> =
        module.method("superseded_map", &[&rows])?.decode_json()?;
    let rows: BTreeMap<String, Vec<String>> = rows.decode_json()?;
    let mut latest = None;
    for (id, lines) in rows {
        if retired.contains_key(&id) {
            continue;
        }
        for line in &lines {
            let cell = py.decode(&module.method("_decision_cell", &[&py.text(line)?])?)?;
            let parts: Vec<_> = cell
                .trim()
                .trim_matches(['`', '*', '_'])
                .split_whitespace()
                .map(|part| part.trim_matches(['`', '*']))
                .collect();
            let ["HOLD", "idle-claim", key, tail @ ..] = parts.as_slice() else {
                continue;
            };
            if *key != claim.key {
                continue;
            }
            let [epoch, until] = tail else {
                return Err("invalid claim hold syntax".into());
            };
            let epoch = epoch
                .parse::<i64>()
                .map_err(|_| "invalid claim hold epoch")?;
            if epoch != claim.epoch {
                continue;
            }
            let until = seconds(until).ok_or("invalid claim hold expiry")?;
            if lines.len() != 1 {
                return Err("ambiguous claim hold decision".into());
            }
            latest = latest.max(Some(until));
        }
    }
    Ok(latest)
}
