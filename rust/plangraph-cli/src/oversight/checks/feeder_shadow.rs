//! Compare the local feeder's last 30 minutes of shadow batches with real writer runs.
use super::{Context, Observation};
use crate::feeder::shadow::{item_keys, Shadow, WINDOW_SECONDS};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;

pub(in crate::oversight) const ID: &str = "feeder.shadow";

/// Read the atomically published sample window if this host runs a shadow.
pub(super) fn read(probe: &dyn super::Probe, home: &Path) -> Result<Option<Vec<Shadow>>, String> {
    let path = home.join(".local/state/plangraph/feeder/shadow.json");
    probe
        .read_file(&path)?
        .map(|bytes| {
            serde_json::from_slice(&bytes).map_err(|_| "invalid feeder shadow history".into())
        })
        .transpose()
}

/// Read shadow history and the native records used by the writer health checks.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let Some(samples) = read(ctx.probe, ctx.home)? else {
        return Err("feeder shadow history missing".into());
    };
    let (runs, coverage) = super::operational::sources::runs(ctx)?;
    let data = comparison(&samples, &runs, ctx.host, ctx.now);
    let missing = data["samples"] == 0;
    Ok(Observation {
        signals: Vec::new(),
        data,
        complete: !missing && coverage.is_none(),
        blind: missing
            .then(|| "no feeder shadow tick in the last 30 minutes".into())
            .or(coverage),
    })
}

/// Compare distinct batch placements by host and retain idle slots and stop reasons.
fn comparison(samples: &[Shadow], runs: &[Value], host: &str, now: i64) -> Value {
    let window = now.saturating_sub(WINDOW_SECONDS)..=now;
    let recent: Vec<_> = samples
        .iter()
        .filter(|row| window.contains(&row.at))
        .collect();
    let shadow: BTreeSet<_> = recent
        .iter()
        .flat_map(|row| {
            row.batches
                .iter()
                .map(|keys| (row.host.as_str(), keys.clone()))
        })
        .collect();
    let placed: BTreeSet<_> = runs
        .iter()
        .filter_map(|row| {
            let at = row["started"].as_f64()?;
            if row["role"] != "implement"
                || row["dry_run"] == true
                || matches!(
                    row["status"].as_str(),
                    Some("dry_run" | "refused" | "queued" | "skipped")
                )
                || row["overflow_remote"] == true
                || row["origin_receipt"] == true
                || !window.contains(&(at as i64))
            {
                return None;
            }
            let mut keys = item_keys(row);
            if keys.is_empty() {
                keys = item_keys(&row["card"]);
            }
            let placement = row["placement_host"]
                .as_str()
                .or_else(|| row["host"].as_str())
                .unwrap_or(host);
            (!keys.is_empty()).then_some((placement, keys))
        })
        .collect();
    let placements = |pairs: Vec<&(&str, Vec<String>)>| {
        pairs
            .into_iter()
            .map(|(host, keys)| json!({"host":host,"items":keys}))
            .collect::<Vec<_>>()
    };
    let idle: Vec<_> = recent
        .iter()
        .filter(|row| row.idle_slots > 0 || row.batches.is_empty())
        .map(|row| {
            json!({"at":row.at,"host":row.host,"slots":row.idle_slots,
                         "reason":row.reason,"refusals":row.refusals})
        })
        .collect();
    json!({
        "window_seconds": WINDOW_SECONDS,
        "samples": recent.len(),
        "matched": shadow.intersection(&placed).count(),
        "shadow_only": placements(shadow.difference(&placed).collect()),
        "placed_only": placements(placed.difference(&shadow).collect()),
        "idle": idle
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A batch placed on the wrong host disagrees even when its items match.
    #[test]
    fn reports_host_mismatches_and_idle_slots_within_the_window() {
        let samples: Vec<Shadow> = serde_json::from_value(json!([
            {"at":2000,"host":"fixture-a","batches":[["demo:A","demo:B"],["demo:C"]],
             "idle_slots":1,"reason":"ram","refusals":["ram"]},
            {"at":100,"host":"fixture-a","batches":[["demo:OLD"]],
             "idle_slots":0,"reason":"eligible","refusals":[]}
        ]))
        .unwrap();
        let runs = [
            json!({"started":2001.5,"host":"fixture-b","role":"implement",
                   "card":{"item_keys":["demo:B","demo:A"]}}),
            json!({"started":2004,"role":"implement","item_key":"demo:C"}),
            json!({"started":100,"role":"implement","item_key":"demo:OLD"}),
            json!({"started":2004,"role":"review","item_key":"demo:D"}),
            json!({"started":2004,"role":"implement","host":"fixture-a",
                   "status":"refused","item_keys":["demo:A","demo:B"]}),
            json!({"started":2004,"role":"implement","dry_run":true,"item_key":"demo:DRY"}),
            json!({"started":2004,"role":"implement","status":"queued","item_key":"demo:QUEUE"}),
        ];
        let row = comparison(&samples, &runs, "fixture-a", 2005);
        assert_eq!(row["matched"], 1);
        assert_eq!(
            row["shadow_only"],
            json!([{"host":"fixture-a","items":["demo:A","demo:B"]}])
        );
        assert_eq!(
            row["placed_only"],
            json!([{"host":"fixture-b","items":["demo:A","demo:B"]}])
        );
        assert_eq!(row["idle"][0]["slots"], 1);
        assert_eq!(row["idle"][0]["reason"], "ram");
        assert_eq!(row["samples"], 1);
    }
}
