//! Publish the Keeper's aggregate script gate observations on the plan telemetry page.
use crate::{
    feeder::{SlowKeeper, Transport},
    script_gate::Count,
    throughput::page::{self, Chart, Dimensions},
};
use std::collections::{BTreeMap, BTreeSet};

/// Fetch the count projection with the plan reader and only display published host labels.
pub(super) fn load(env: &BTreeMap<String, String>, hosts: &BTreeSet<&str>) -> Vec<Chart> {
    let mut inventory = Chart::new(
        "script-gate-counts",
        "Script gate counts",
        "count",
        "Keeper hourly script gate observations",
        true,
        "No script gate samples are available.",
    );
    let mut automation = Chart::new(
        "script-gate-native",
        "Operations performed by Plangraph",
        "%",
        "Keeper hourly script gate observations",
        true,
        "No automation samples are available.",
    );
    if env.contains_key("PG_URL") && env.contains_key("PG_TOKEN_FILE") {
        let keeper = SlowKeeper {
            env,
            max_time_secs: 2,
        };
        if let Ok(body) = keeper.call("script_gate?fmt=json", None) {
            if let Ok(counts) = serde_json::from_value::<Vec<Count>>(body["counts"].clone()) {
                for count in counts {
                    if hosts.contains(count.host.as_str()) {
                        add(&mut inventory, &mut automation, count);
                    }
                }
            }
        }
    }
    vec![inventory, automation]
}

/// Keep unknown counts and hours with incomplete filesystem observations as gaps.
fn add(inventory: &mut Chart, automation: &mut Chart, count: Count) {
    let at = count.hour * 3600;
    let dimension = |label: &str| Dimensions {
        computer: Some(count.host.clone()),
        label: Some(format!("{} · {label}", count.host)),
        ..Dimensions::default()
    };
    let readable = count.inventory_complete;
    for (label, value) in [
        ("Script files", readable.then_some(count.script_files)),
        (
            "Changed scripts",
            readable.then_some(count.changed_since_yesterday),
        ),
        ("Unlisted scripts running", count.unlisted_running),
        ("Units outside manifest", count.units_outside_manifest),
        ("Refusals", Some(count.refusals)),
        ("Overrides", Some(count.overrides)),
        ("Gate alive", Some(u64::from(count.gate_alive))),
        ("Register entries", Some(count.register_len as u64)),
        ("Expired registrations", Some(count.past_limit as u64)),
    ] {
        if let Some(value) = value {
            inventory.add(dimension(label), page::point(at, value as f64));
            page::note(&mut inventory.through, at);
        }
    }
    for function in ["start", "review", "land"] {
        if let Some(share) = count
            .functions
            .get(function)
            .filter(|share| share.total > 0)
        {
            automation.add(
                dimension(function),
                page::point(at, share.native as f64 * 100.0 / share.total as f64),
            );
            page::note(&mut automation.through, at);
        }
    }
}
