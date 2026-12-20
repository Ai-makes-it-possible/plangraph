//! Interpret Keeper's missing host/unit pairs with the deployment role map and the local owner hold.
use crate::deploy_manifest::{host_roles, live, on_roles, report, this_host_roles, Manifest};
use pg_worker_core::hosts::HostRegistry;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const ROLE_NOT_APPLICABLE: &str = "role_not_applicable";
const MANIFEST: &str = include_str!("../../../../deploy/manifest.toml");

/// Attach local deploy dispositions to the report without changing the Keeper's close decisions.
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
    let config = report::config(&home);
    let Ok(registry) = HostRegistry::load(&config.join("hosts.json")) else {
        return;
    };
    let Ok(manifest) = Manifest::parse(MANIFEST) else {
        return;
    };
    let local_roles = this_host_roles(&config)
        .ok()
        .filter(|roles| !roles.is_empty());
    let local = registry.self_host();
    classify_with(
        response,
        &manifest,
        |name| {
            let host = registry.resolve(name)?;
            if host.id == local.id {
                return local_roles.clone();
            }
            let roles = host.env.get("PG_HOST_ROLES")?;
            host_roles(Some(roles), None)
                .ok()
                .filter(|roles| !roles.is_empty())
        },
        |host| {
            registry
                .resolve(host)
                .is_some_and(|host| host.id == local.id)
                && live::unit_owner_hold("pg-feeder", &home)
        },
    );
}

/// Reclassify feeder holds and exclude known role mismatches from reported missing unit pairs.
fn classify_with(
    response: &mut Value,
    manifest: &Manifest,
    roles_for: impl Fn(&str) -> Option<BTreeSet<String>>,
    held_feeder: impl Fn(&str) -> bool,
) {
    let Some(deployments) = response["deployment_pending"].as_array_mut() else {
        return;
    };
    let mut dispositions = BTreeMap::new();
    for row in deployments {
        let Some(missing) = row["missing"].as_array_mut() else {
            continue;
        };
        let mut held = false;
        let mut excluded = Vec::new();
        missing.retain(|reason| {
            let Some((host, unit)) = reason.as_str().and_then(|reason| reason.split_once(':'))
            else {
                return true;
            };
            let family = manifest
                .unit
                .iter()
                .find(|entry| entry.files.iter().any(|file| file == unit));
            let Some(family) = family else { return true };
            if roles_for(host).is_some_and(|roles| !on_roles(&family.hosts, &roles)) {
                excluded.push(reason.clone());
                return false;
            }
            held |= family.name == "pg-feeder" && held_feeder(host);
            true
        });
        let reason = if held {
            live::OWNER_HOLD
        } else if !excluded.is_empty() && missing.is_empty() {
            ROLE_NOT_APPLICABLE
        } else if !excluded.is_empty() {
            "deploy_pending"
        } else {
            continue;
        };
        let detail = if reason == ROLE_NOT_APPLICABLE {
            &excluded
        } else {
            missing
        };
        let detail = detail
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        if reason != "deploy_pending" {
            row["reason"] = json!(reason);
        }
        if !excluded.is_empty() {
            row["role_exclusions"] = json!(excluded);
        }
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

/// Only a keeper host's feeder pair is held. A worker still needs its snapshot pull.
#[test]
fn deploy_scan_reports_owner_hold_and_applies_snapshot_roles() {
    let manifest = Manifest::parse(MANIFEST).unwrap();
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("feeder.off"), "").unwrap();
    let mut response = json!({
        "listed": [{"key":"plangraph:FEED"}, {"key":"plangraph:PULL"}],
        "deployment_pending": [
            {"key":"plangraph:FEED", "missing":["primary:pg-feeder.timer","live_evidence_missing"]},
            {"key":"plangraph:PULL", "missing":["primary:pg-snapshot-pull.timer","reader:pg-snapshot-pull-health.service"]},
        ],
    });
    classify_with(
        &mut response,
        &manifest,
        |host| {
            Some(BTreeSet::from([if host == "primary" {
                "keeper"
            } else {
                "worker"
            }
            .into()]))
        },
        |host| host == "primary" && live::unit_owner_hold("pg-feeder", home.path()),
    );
    assert_eq!(response["deployment_pending"][0]["reason"], "owner_hold");
    assert_eq!(
        response["listed"][0]["reason"],
        "evidence_unverified: owner_hold: primary:pg-feeder.timer, live_evidence_missing"
    );
    assert_eq!(
        response["deployment_pending"][1]["missing"],
        json!(["reader:pg-snapshot-pull-health.service"])
    );
    assert_eq!(
        response["deployment_pending"][1]["role_exclusions"],
        json!(["primary:pg-snapshot-pull.timer"])
    );
}
