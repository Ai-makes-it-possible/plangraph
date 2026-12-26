//! Read epoch-bound holds from the protected decisions adapter.
use super::{seconds, Claim, Object, Python, Result};
use crate::decision_ledger::{is_retired, retired_ids};
use crate::keeper_policy::refresh_preview::python::decision_reads::head::{self, Document};
use std::collections::BTreeMap;

/// The latest matching expiry and the protected document authorizing the observation.
pub(super) struct Hold<'py> {
    pub(super) expiry: Option<i64>,
    pub(super) document: Document<'py>,
}

/// Read the hold at one protected commit. A malformed hold naming this claim fences release.
pub(super) fn read<'py>(
    py: &'py Python,
    adapter: &Object<'py>,
    claim: &Claim,
) -> Result<Hold<'py>> {
    if !adapter.attr_or_none("_from_origin")?.truth()? || !adapter.attr_or_none("_path")?.truth()? {
        return Err("protected decision log is unavailable".into());
    }
    let document =
        head::read_at_a_commit(py, adapter)?.map_err(|_| "protected decision log is unreadable")?;
    let module = py.module("plangraph.keeper.evidence_decisions")?;
    let rows = module.method("parse_rows", &[&document.text])?;
    let retired = retired_ids(&py.decode(&document.text)?);
    let rows: BTreeMap<String, Vec<String>> = rows.decode_json()?;
    let mut latest = None;
    for (id, lines) in rows {
        if is_retired(&retired, &id) {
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
    Ok(Hold {
        expiry: latest,
        document,
    })
}
