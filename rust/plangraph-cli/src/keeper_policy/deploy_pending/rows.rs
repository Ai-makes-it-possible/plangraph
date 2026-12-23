//! The `(host, unit)` pairs deploy refs prove, as `proven_pairs` in the Keeper's evidence types.
use crate::deploy_manifest::stamp::object_id;
use serde_json::Value;
use std::collections::BTreeSet;

fn commit(value: &Value) -> bool {
    value.as_str().is_some_and(object_id)
}

/// The binaries an aggregate host-sync receipt, recorded as a row or current, installed per host.
fn released(reference: &Value) -> Vec<(String, String)> {
    let (Some(hosts), Some(landings), Some(binaries)) = (
        reference["hosts"].as_object(),
        reference["landings"].as_array(),
        reference["binaries"].as_object(),
    ) else {
        return Vec::new();
    };
    if reference["source"] != "host-sync"
        || hosts.is_empty()
        || landings.is_empty()
        || !hosts.values().all(commit)
        || !landings.iter().all(commit)
    {
        return Vec::new();
    }
    binaries
        .iter()
        .filter(|(host, _)| hosts.contains_key(*host))
        .flat_map(|(host, units)| {
            units
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|unit| unit.starts_with("bin:"))
                .map(move |unit| (host.clone(), unit.to_owned()))
        })
        .collect()
}

/// The pairs of the rows recorded since `landed`; a oneshot service counts beside its active timer.
pub(super) fn proven(
    rows: &[(Value, Option<f64>)],
    landed: Option<i64>,
) -> BTreeSet<(String, String)> {
    let refs: Vec<&Value> = rows
        .iter()
        .filter(|(_, at)| {
            at.zip(landed)
                .is_none_or(|(at, landed)| at >= landed as f64)
        })
        .map(|(reference, _)| reference)
        .collect();
    let pair = |reference: &Value| {
        Some((
            reference["host"].as_str()?.to_owned(),
            reference["unit"].as_str()?.to_owned(),
        ))
    };
    let active: BTreeSet<_> = refs
        .iter()
        .filter(|reference| reference["is_active"] == "active")
        .filter_map(|reference| pair(reference))
        .collect();
    let mut proven: BTreeSet<_> = refs
        .iter()
        .flat_map(|reference| released(reference))
        .collect();
    for reference in refs {
        let Some((host, unit)) = pair(reference).filter(|_| reference["source"] != "host-sync")
        else {
            continue;
        };
        let timer = unit
            .strip_suffix(".service")
            .filter(|_| reference["type"] == "oneshot" && !unit.starts_with("bin:"))
            .map(|stem| (host.clone(), format!("{stem}.timer")));
        if timer.is_none_or(|timer| active.contains(&timer)) {
            proven.insert((host, unit));
        }
    }
    proven
}
