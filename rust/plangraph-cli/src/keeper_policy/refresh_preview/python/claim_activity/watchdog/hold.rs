//! Read epoch-bound holds from the protected decisions adapter.
use super::{seconds, Claim, Object, Python, Result};
use crate::decision_ledger::{is_retired, DecisionLog};
use crate::keeper_policy::claim_activity::hold_fields;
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
    let text = py.decode(&document.text)?;
    let log = DecisionLog::parse(&text)?;
    let expiry = expiry(py, &log, claim)?;
    Ok(Hold { expiry, document })
}

/// A claim stays held when either interpretation has a matching active hold.
fn expiry(py: &Python, log: &DecisionLog<'_>, claim: &Claim) -> Result<Option<i64>> {
    let module = py.module("plangraph.keeper.evidence_decisions")?;
    let strict_retired = log.retired();
    let legacy_retired = log.legacy_retired();
    let retired = strict_retired
        .intersection(&legacy_retired)
        .copied()
        .collect();
    let evaluate = |document: &str| {
        let rows = module
            .method("parse_rows", &[&py.text(document)?])?
            .decode_json()?;
        latest_hold(py, &module, rows, &retired, claim)
    };
    Ok(evaluate(log.raw())?.max(evaluate(&log.adapter_prose())?))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;

    #[test]
    fn watchdog_preserves_legacy_hold_until_the_matching_epoch_expires() {
        let Some(py) = interpreter_for(
            module_path!(),
            "watchdog_preserves_legacy_hold_until_the_matching_epoch_expires",
        ) else {
            return;
        };
        let mut claim = Claim {
            key: "fixture:ITEM".into(),
            project: "fixture".into(),
            track: None,
            state: "claimed".into(),
            epoch: 7,
            claimed_by: Some("fixture".into()),
            delegate: None,
            lease_until: None,
            priority: 10,
        };
        let day = "2030-01-01T00:00:00Z";
        let hold = format!("| D-42 | fixture | HOLD idle-claim fixture:ITEM 7 {day} |\n");
        let withdraw = "| D-43 | fixture | Withdraws D-42 |\n";
        let evaluate = |document: &str, claim: &Claim| {
            expiry(&py, &DecisionLog::parse(document).unwrap(), claim).unwrap()
        };
        assert_eq!(
            evaluate(&format!("~~~\n```\n{hold}~~~\n"), &claim),
            seconds(day)
        );
        assert_eq!(
            evaluate(&format!("{hold}~~~\n```\n{withdraw}~~~\n"), &claim),
            seconds(day)
        );
        assert_eq!(evaluate(&format!("{hold}{withdraw}"), &claim), None);
        claim.epoch += 1;
        assert_eq!(evaluate(&hold, &claim), None);
    }
}

/// Read the latest hold in one view, failing closed for ambiguous or malformed matching rows.
fn latest_hold(
    py: &Python,
    module: &Object<'_>,
    rows: BTreeMap<String, Vec<String>>,
    retired: &std::collections::BTreeSet<u64>,
    claim: &Claim,
) -> Result<Option<i64>> {
    let mut latest = None;
    for (id, lines) in rows {
        if is_retired(retired, &id) {
            continue;
        }
        for line in &lines {
            let cell = py.decode(&module.method("_decision_cell", &[&py.text(line)?])?)?;
            let Some(mut fields) = hold_fields(&cell) else {
                continue;
            };
            if fields.next() != Some(claim.key.as_str()) {
                continue;
            }
            let (Some(epoch), Some(until), None) = (fields.next(), fields.next(), fields.next())
            else {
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
