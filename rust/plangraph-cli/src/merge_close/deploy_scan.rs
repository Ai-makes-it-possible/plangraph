//! Label the pairs Keeper still misses that the local owner hold covers.
use crate::deploy_manifest::{live, report};
use pg_worker_core::hosts::HostRegistry;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

/// Attach the local owner hold to the report without changing the Keeper's close decisions.
pub(crate) fn classify(response: &mut Value) {
    if !response["deployment_pending"]
        .as_array()
        .is_some_and(|rows| !rows.is_empty())
    {
        return;
    }
    let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
    else {
        return;
    };
    classify_at(response, &home, &report::config(&home));
}

/// Resolve the production roster and local hold for a supplied host configuration.
fn classify_at(response: &mut Value, home: &Path, config: &Path) {
    let Ok(registry) = HostRegistry::load(&config.join("hosts.json")) else {
        return;
    };
    let local = registry.self_host();
    classify_with(response, |host| {
        registry
            .resolve(host)
            .is_some_and(|host| host.id == local.id)
            && live::unit_owner_hold("pg-feeder", home)
    });
}

/// Reclassify rows whose missing feeder pairs the owner hold covers.
fn classify_with(response: &mut Value, held_feeder: impl Fn(&str) -> bool) {
    let Some(deployments) = response["deployment_pending"].as_array_mut() else {
        return;
    };
    let mut dispositions = BTreeMap::new();
    for row in deployments {
        let classified = row.get("owner_holds").is_some();
        let Some(missing) = row["missing"].as_array() else {
            continue;
        };
        let held: Vec<Value> = missing
            .iter()
            .filter(|reason| {
                reason
                    .as_str()
                    .and_then(|reason| reason.split_once(':'))
                    .is_some_and(|(host, unit)| {
                        unit.starts_with("pg-feeder.") && off(unit) && held_feeder(host)
                    })
            })
            .cloned()
            .collect();
        let reason = if !held.is_empty() && held.len() == missing.len() {
            live::OWNER_HOLD
        } else if !held.is_empty() || classified {
            "deploy_pending"
        } else {
            continue;
        };
        let detail = missing
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        if reason != "deploy_pending" {
            row["reason"] = json!(reason);
        } else if let Some(fields) = row.as_object_mut() {
            fields.remove("reason");
        }
        row["owner_holds"] = json!(held);
        if let Some(key) = row["key"].as_str() {
            dispositions.insert(
                key.to_owned(),
                format!("evidence_unverified: {reason}: {detail}"),
            );
        }
    }
    if let Some(listed) = response["listed"].as_array_mut() {
        for row in listed {
            if let Some(reason) = row["key"].as_str().and_then(|key| dispositions.get(key)) {
                row["reason"] = json!(reason);
            }
        }
    }
}

/// Whether the pair carries a reading of its unit as inactive; anything unread is not off.
fn off(pair: &str) -> bool {
    let Some((_, notes)) = pair.split_once(" (") else {
        return false;
    };
    let notes: Vec<_> = notes.trim_end_matches(')').split("; ").collect();
    let inactive = |note: &&str| matches!(*note, "unit inactive" | "timer inactive");
    notes.iter().any(inactive)
        && notes
            .iter()
            .all(|note| inactive(note) || *note == "roles unreadable")
}

/// Whether a missing pair is covered by the owner hold in this deployment row.
pub(crate) fn held_pair(row: &Value, pair: &str) -> bool {
    row["owner_holds"]
        .as_array()
        .is_some_and(|pairs| pairs.iter().any(|value| value.as_str() == Some(pair)))
}

/// The production classifier resolves aliases and the local hold.
#[test]
fn deploy_scan_reports_the_feeder_owner_hold() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("feeder.off"), "").unwrap();
    let mut registry = HostRegistry::from_json_str(include_str!(
        "../../../../docs/schemas/examples/hosts.example.json"
    ))
    .unwrap();
    registry.hosts.truncate(2);
    let local = &mut registry.hosts[0];
    local.id = "fixture-local".into();
    local.aliases = vec!["primary".into()];
    registry.self_host = local.id.clone();
    let reader = &mut registry.hosts[1];
    reader.id = "fixture-remote".into();
    reader.aliases = vec!["reader".into()];
    std::fs::write(
        config.join("hosts.json"),
        serde_json::to_vec(&registry).unwrap(),
    )
    .unwrap();
    let mut response = json!({
        "listed": [{"key":"plangraph:MIXED"},{"key":"plangraph:HELD"},{"key":"plangraph:REMOTE"}],
        "deployment_pending": [
            {"key":"plangraph:MIXED", "missing":["PRIMARY:pg-feeder.timer (timer inactive)","reader:pg-snapshot-pull.timer","live_evidence_missing"]},
            {"key":"plangraph:HELD", "missing":["fixture-local:pg-feeder.timer (unit inactive)","primary:pg-feeder.service (roles unreadable; timer inactive)"]},
            {"key":"plangraph:REMOTE", "missing":["reader:pg-feeder.timer"]},
            {"key":"plangraph:FAILED", "missing":["primary:pg-feeder.service (unit failed)"]},
            // Nothing read says these are off.
            {"key":"plangraph:UNKNOWN", "missing":["primary:pg-feeder.timer","primary:pg-feeder.service (roles unreadable)"]},
        ],
    });
    classify_at(&mut response, home.path(), &config);
    let rows = &response["deployment_pending"];
    assert!(rows[0].get("reason").is_none());
    assert_eq!(
        rows[0]["owner_holds"],
        json!(["PRIMARY:pg-feeder.timer (timer inactive)"])
    );
    assert_eq!(response["listed"][0]["reason"], "evidence_unverified: deploy_pending: PRIMARY:pg-feeder.timer (timer inactive), reader:pg-snapshot-pull.timer, live_evidence_missing");
    assert_eq!(rows[1]["reason"], "owner_hold");
    // A failed unit is a failure, whatever the hold says.
    assert!(rows[3].get("reason").is_none());
    assert!(rows[3].get("owner_holds").is_none());
    assert!(rows[4].get("reason").is_none());
    assert!(rows[4].get("owner_holds").is_none());
    assert!(rows[2].get("reason").is_none());
    assert!(rows[2].get("owner_holds").is_none());
    let mut text = String::new();
    super::deployment_text(&mut text, &rows[0]);
    assert!(text.starts_with("deployment-pending\t"), "{text}");
    assert!(
        text.contains(
            "PRIMARY:pg-feeder.timer (timer inactive) (owner_hold),reader:pg-snapshot-pull.timer"
        ),
        "{text}"
    );
    let classified = response.clone();
    classify_at(&mut response, home.path(), &config);
    assert_eq!(response, classified);
}
