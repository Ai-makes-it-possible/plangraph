//! Interpret Keeper's missing host/unit pairs with the deployment role map and the local owner hold.
use crate::deploy_manifest::{live, on_roles, report, roles, Manifest};
use pg_worker_core::hosts::HostRegistry;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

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
    classify_at(
        response,
        &home,
        &report::config(&home),
        std::env::var("PG_HOST_ROLES").ok().as_deref(),
    );
}

/// Resolve the production roster and local overrides for a supplied host configuration.
fn classify_at(response: &mut Value, home: &Path, config: &Path, configured: Option<&str>) {
    let Ok(registry) = HostRegistry::load(&config.join("hosts.json")) else {
        return;
    };
    let Ok(manifest) = Manifest::parse(MANIFEST) else {
        return;
    };
    let local = registry.self_host();
    let local_roles = roles::configured_host_roles(config, configured)
        .and_then(|roles| roles.map_or_else(|| roles::registry_host_roles(local), Ok))
        .ok()
        .filter(|roles| !roles.is_empty());
    classify_with(
        response,
        &manifest,
        |name| {
            let host = registry.resolve(name)?;
            if host.id == local.id {
                return local_roles.clone();
            }
            roles::registry_host_roles(host)
                .ok()
                .filter(|roles| !roles.is_empty())
        },
        |host| {
            registry
                .resolve(host)
                .is_some_and(|host| host.id == local.id)
                && live::unit_owner_hold("pg-feeder", home)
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
        let classified = row.get("owner_holds").is_some();
        let mut excluded = row["role_exclusions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let Some(missing) = row["missing"].as_array_mut() else {
            continue;
        };
        let mut held = Vec::new();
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
            if family.name == "pg-feeder" && held_feeder(host) {
                held.push(reason.clone());
            }
            true
        });
        let reason = if !held.is_empty() && held.len() == missing.len() {
            live::OWNER_HOLD
        } else if !excluded.is_empty() && missing.is_empty() {
            ROLE_NOT_APPLICABLE
        } else if !excluded.is_empty() || !held.is_empty() || classified {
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
        } else if let Some(fields) = row.as_object_mut() {
            fields.remove("reason");
        }
        row["owner_holds"] = json!(held);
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

/// Whether a missing pair is covered by the owner hold in this deployment row.
pub(crate) fn held_pair(row: &Value, pair: &str) -> bool {
    row["owner_holds"]
        .as_array()
        .is_some_and(|pairs| pairs.iter().any(|value| value.as_str() == Some(pair)))
}

/// The production classifier resolves aliases, local holds and configured reader roles.
#[test]
fn deploy_scan_reports_owner_hold_and_applies_snapshot_roles() {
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
    local.env.insert("PG_HOST_ROLES".into(), "keeper".into());
    registry.self_host = local.id.clone();
    let reader = &mut registry.hosts[1];
    reader.id = "fixture-remote".into();
    reader.aliases = vec!["reader".into()];
    reader.env.insert("PG_HOST_ROLES".into(), "worker".into());
    let write_registry = |registry: &HostRegistry| {
        std::fs::write(
            config.join("hosts.json"),
            serde_json::to_vec(registry).unwrap(),
        )
        .unwrap();
    };
    write_registry(&registry);
    let raw = json!({
        "listed": [
            {"key":"plangraph:MIXED"},{"key":"plangraph:PULL"},
            {"key":"plangraph:HELD"},{"key":"plangraph:EXCLUDED"},
            {"key":"plangraph:REMOTE"}
        ],
        "deployment_pending": [
            {"key":"plangraph:MIXED", "missing":["PRIMARY:pg-feeder.timer","reader:pg-snapshot-pull.timer","live_evidence_missing"]},
            {"key":"plangraph:PULL", "missing":["primary:pg-snapshot-pull.timer","reader:pg-snapshot-pull-health.service"]},
            {"key":"plangraph:HELD", "missing":["fixture-local:pg-feeder.timer","primary:pg-feeder.service"]},
            {"key":"plangraph:EXCLUDED", "missing":["primary:pg-snapshot-pull.timer"]},
            {"key":"plangraph:REMOTE", "missing":["reader:pg-feeder.timer"]},
        ],
    });
    let mut response = raw.clone();
    classify_at(&mut response, home.path(), &config, None);
    let rows = &response["deployment_pending"];
    assert!(rows[0].get("reason").is_none());
    assert_eq!(rows[0]["owner_holds"], json!(["PRIMARY:pg-feeder.timer"]));
    assert_eq!(response["listed"][0]["reason"], "evidence_unverified: deploy_pending: PRIMARY:pg-feeder.timer, reader:pg-snapshot-pull.timer, live_evidence_missing");
    assert_eq!(
        rows[1]["missing"],
        json!(["reader:pg-snapshot-pull-health.service"])
    );
    assert_eq!(
        response["listed"][1]["reason"],
        "evidence_unverified: deploy_pending: reader:pg-snapshot-pull-health.service"
    );
    assert_eq!(rows[2]["reason"], "owner_hold");
    assert_eq!(rows[3]["reason"], "role_not_applicable");
    assert_eq!(rows[3]["missing"], json!([]));
    assert_eq!(
        rows[3]["role_exclusions"],
        json!(["primary:pg-snapshot-pull.timer"])
    );
    assert_eq!(rows[4]["reason"], "role_not_applicable");
    assert_eq!(rows[4]["owner_holds"], json!([]));
    let mut text = String::new();
    super::deployment_text(&mut text, &rows[0]);
    assert!(text.starts_with("deployment-pending\t"), "{text}");
    assert!(
        text.contains("PRIMARY:pg-feeder.timer (owner_hold),reader:pg-snapshot-pull.timer"),
        "{text}"
    );
    let classified = response.clone();
    classify_at(&mut response, home.path(), &config, None);
    assert_eq!(response, classified);

    registry.hosts[0].env.remove("PG_HOST_ROLES");
    registry.hosts[1]
        .env
        .insert("PG_HOST_ROLES".into(), "worker, keeper".into());
    write_registry(&registry);
    let mut unknown = raw;
    classify_at(&mut unknown, home.path(), &config, None);
    assert_eq!(
        unknown["deployment_pending"][3]["missing"],
        json!(["primary:pg-snapshot-pull.timer"])
    );
    assert!(unknown["deployment_pending"][3]["reason"].is_null());
    assert_eq!(
        unknown["deployment_pending"][4]["missing"],
        json!(["reader:pg-feeder.timer"])
    );
    assert!(unknown["deployment_pending"][4]["reason"].is_null());
}
