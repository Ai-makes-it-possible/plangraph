//! Claimable lanes before and after the gate, read from one ledger snapshot.
use super::{check, confirmation, gone, item_id, Judged, Ledger};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Per-project numbers of the stop rule.
#[derive(Debug, Default, Serialize)]
pub struct Counts {
    pub claimable_before: i64,
    pub claimable_after: i64,
    pub refreshable_stale: i64,
    pub needs_spec: i64,
    pub spec_stale: i64,
    pub confirmed: i64,
    pub live_with_findings: Vec<String>,
    pub refresh_due: i64,
    pub loss: i64,
    /// Loss strictly above one third of the baseline stops the rollout of an enforced project.
    pub stop: bool,
}

/// One lane of the snapshot: `live` lanes are claimed, the others claimable before the gate.
pub struct Lane<'a> {
    pub key: &'a str,
    pub project: &'a str,
    pub live: bool,
    pub judged: Result<Judged, String>,
    /// A refresh run can repair its stale packet.
    pub refreshable: bool,
}

/// Compare claimable lanes before and after the gate without writing anything.
pub fn counts(
    ledger: &dyn Ledger,
    lanes: &[Lane<'_>],
    now: f64,
) -> Result<BTreeMap<String, Counts>, String> {
    let mut report = BTreeMap::<String, Counts>::new();
    let due: BTreeSet<_> = ledger.list("due")?.into_iter().map(|row| row.0).collect();
    for lane in lanes {
        let judged = lane.judged.as_ref().map_err(String::as_str);
        let verdict = check(ledger, judged, lane.key, now, false)?;
        let row = report.entry(lane.project.into()).or_default();
        if let Ok(judged) = judged {
            let id = item_id(lane.key);
            let holds = confirmation(ledger, lane.key)?
                .is_some_and(|proof| proof.holds(&judged.tree, id, now));
            row.confirmed += i64::from(holds);
        }
        row.refresh_due += i64::from(due.contains(lane.key));
        match verdict.code {
            Some("needs_spec") => row.needs_spec += 1,
            Some("spec_stale") => row.spec_stale += 1,
            _ => {}
        }
        if lane.live {
            if let Some(code) = verdict.code {
                row.live_with_findings.push(format!("{}: {code}", lane.key));
            }
            continue;
        }
        row.claimable_before += 1;
        row.claimable_after += i64::from(verdict.code.is_none());
        if verdict.code == Some("spec_stale") && lane.refreshable {
            let kept = judged.is_ok_and(|judged| {
                gone(ledger, judged, lane.key).is_ok_and(|paths| paths.is_empty())
            });
            row.refreshable_stale += i64::from(kept);
        }
    }
    for row in report.values_mut() {
        row.loss = row.claimable_before - row.claimable_after - row.refreshable_stale;
        row.stop = row.loss * 3 > row.claimable_before;
    }
    Ok(report)
}
