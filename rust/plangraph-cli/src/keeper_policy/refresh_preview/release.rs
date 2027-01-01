//! Require the configured host-sync release while preserving Keeper's close transaction.
use super::{Object, Python, Result};
use crate::{
    deploy_manifest::stamp::object_id, host_sync::release::fleet, keeper_policy::HostScope,
};
use serde::de::IgnoredAny;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant},
};

pub(in crate::keeper_policy::refresh_preview) mod closing;
pub(super) mod watch;

const RELEASE_SECONDS: f64 = 14.;
type History = BTreeMap<String, (Vec<String>, IgnoredAny)>;
/// A host's release, ancestry, binaries, unit health and optional activation identity.
type HostRelease = (
    String,
    BTreeSet<String>,
    BTreeSet<String>,
    Value,
    Option<String>,
);
type Coverage = BTreeMap<String, Option<HostRelease>>;

/// Read the roster once after ref and candidate warming, then index coverage by release SHA.
pub(super) fn snapshot<'py>(py: &'py Python, scan: &Object<'py>) -> Result<Object<'py>> {
    let project = "plangraph";
    let coverage = read_coverage(py, scan, project).unwrap_or_else(|error| {
        eprintln!("keeper: host_sync_release_receipts_unavailable: {error}");
        BTreeMap::new()
    });
    for (host, receipt) in &coverage {
        if !comparable(receipt) {
            eprintln!(
                "{}",
                json!({"event":"host_sync_release_receipt_unavailable", "host":host})
            );
        }
    }
    py.arguments(&[&py.text(project)?, &py.json(&coverage)?])
}

/// Keep transport and ancestry reads within the time reserved for receipts.
fn read_coverage(py: &Python, scan: &Object<'_>, project: &str) -> Result<Coverage> {
    let Some(registry) = std::env::var_os("PG_LANDING_HOSTS").filter(|path| !path.is_empty())
    else {
        return Ok(BTreeMap::new());
    };
    let index = scan.attr("_warmed")?.method("get", &[&py.text(project)?])?;
    if !index.truth()? {
        return Ok(BTreeMap::new());
    }
    let allowance = super::observations::timeout(py, RELEASE_SECONDS)?;
    let started = Instant::now();
    let deadline = started + Duration::from_secs_f64(allowance);
    let reports = py
        .native(|| fleet::read(Path::new(&registry), Duration::from_secs_f64(allowance)))
        .map_err(|_| "cannot read landing host registry")?;
    let history: History = index
        .method("get", &[&py.text("merged_history")?, &py.dict()?])?
        .decode_json()?;
    let coverage = coverage(&history, reports, deadline);
    eprintln!(
        "{}",
        json!({
            "event": "merge_refresh_release_snapshot",
            "elapsed_ms": started.elapsed().as_millis(),
            "hosts": coverage.len(),
            "unavailable": coverage.values().filter(|receipt| !comparable(receipt)).count(),
        })
    );
    Ok(coverage)
}

/// Whether the receipt's revision could be placed in the warmed copy.
fn comparable(receipt: &Option<HostRelease>) -> bool {
    receipt
        .as_ref()
        .is_some_and(|(_, ancestors, ..)| !ancestors.is_empty())
}

/// Share ancestry for equal revisions while retaining every host with an unavailable receipt.
/// Unit health needs no ancestry: without one the receipt proves no landing but keeps its health.
fn coverage(
    history: &History,
    reports: BTreeMap<String, Option<Value>>,
    deadline: Instant,
) -> Coverage {
    let mut ancestors = BTreeMap::new();
    reports
        .into_iter()
        .map(|(host, report)| {
            let evidence = report.and_then(|report| {
                let revision = report["revision"].as_str().filter(|sha| object_id(sha))?;
                let binaries = report["binaries"].as_object()?;
                let included = history.contains_key(revision).then(|| {
                    ancestors.entry(revision.to_owned()).or_insert_with(|| {
                        let mut seen = BTreeSet::new();
                        let mut todo = vec![revision];
                        while let Some(sha) = todo.pop() {
                            if Instant::now() >= deadline {
                                return None;
                            }
                            if seen.insert(sha.to_owned()) {
                                todo.extend(
                                    history
                                        .get(sha)
                                        .into_iter()
                                        .flat_map(|row| row.0.iter().map(String::as_str)),
                                );
                            }
                        }
                        Some(seen)
                    })
                });
                let installed = binaries
                    .keys()
                    .map(|name| name.strip_suffix(".exe").unwrap_or(name).to_owned())
                    .collect();
                Some((
                    revision.to_owned(),
                    included.and_then(|seen| seen.clone()).unwrap_or_default(),
                    installed,
                    report["unit_health"].clone(),
                    report["activation"].as_str().map(str::to_owned),
                ))
            });
            (host, evidence)
        })
        .collect()
}

/// Explain a missing receipt only when the item's effective host scope requires it.
pub(super) fn unavailable_hosts(
    named: BTreeSet<String>,
    reporting: BTreeSet<String>,
    available: impl Fn(&str) -> Result<bool>,
) -> Result<Option<String>> {
    let required = HostScope { named, reporting }.required();
    let mut unavailable = Vec::new();
    for host in &required {
        if !available(host)? {
            unavailable.push(host.as_str());
        }
    }
    Ok((!unavailable.is_empty()).then(|| {
        format!(
            "host_sync_release_receipt_unavailable: {}",
            unavailable.join(", ")
        )
    }))
}

/// Apply the release gate only while the native automatic close evaluates this page.
pub(super) fn with_gate<'py, T>(
    py: &'py Python,
    store: &Object<'py>,
    call: impl FnOnce() -> Result<T>,
) -> Result<T> {
    if !install_gate(py, store)? {
        return call();
    }
    let result = call();
    store.delete("_record_evidence")?;
    store.delete("_live_status")?;
    result
}

/// Install the release gate with its receipt deduplication on the writer or a preview view.
pub(super) fn install_gate(py: &Python, store: &Object<'_>) -> Result<bool> {
    if !configured() {
        return Ok(false);
    }
    let class = py.module("builtins")?.method("type", &[store])?;
    // A committed view is copied from the writer. Bind its methods to the view's own connection.
    let bind = |name| class.attr(name)?.method("__get__", &[store, &class]);
    let live = py.release_gate(store, &bind("_live_status")?)?;
    let record = py.release_record(store, &bind("_record_evidence")?)?;
    let hooks = py.dict()?;
    hooks.method("__setitem__", &[&py.text("_live_status")?, &live])?;
    hooks.method("__setitem__", &[&py.text("_record_evidence")?, &record])?;
    store.attr("__dict__")?.method("update", &[&hooks])?;
    Ok(true)
}

/// Enable release gating when Keeper has a landing host roster.
fn configured() -> bool {
    std::env::var_os("PG_LANDING_HOSTS").is_some_and(|path| !path.is_empty())
}

/// Require a verified release on the read side; the write side reads the verified row just stored.
pub(super) fn requires_receipt(
    item: &Value,
    merge_project: &Value,
    release_project: &Value,
) -> bool {
    item["state"] == "open"
        && merge_project.is_string()
        && merge_project == release_project
        && item.get("_live_floor").is_none()
}

/// Match a verified receipt from this item epoch for precisely the same set of landings.
pub(super) fn already_recorded(rows: &[Value], item: &Value, offered: &Value) -> bool {
    let landings = |row: &Value| -> Option<BTreeSet<String>> {
        row["landings"]
            .as_array()?
            .iter()
            .map(|sha| sha.as_str().map(str::to_owned))
            .collect()
    };
    let Some(wanted) = landings(offered).filter(|keys| !keys.is_empty()) else {
        return false;
    };
    rows.iter().any(|row| {
        row["kind"] == "deploy"
            && row["verified"] == true
            && row["epoch"] == item["epoch"]
            && row["ref"]["source"] == "host-sync"
            && landings(&row["ref"]).is_some_and(|previous| previous == wanted)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    /// A silent host refuses only the cards that require it.
    fn host_sync_coverage_retains_an_unavailable_host_and_indexes_the_healthy_release() {
        let merge = "a".repeat(40);
        let revision = "b".repeat(40);
        let history =
            serde_json::from_value(json!({&revision:[[&merge], null], &merge:[[], null]})).unwrap();
        let reports = BTreeMap::from([
            (
                "ready".into(),
                Some(
                    json!({"revision": revision, "binaries": {"plangraph.exe": "digest"},
                    "unit_health": {"job.service": {"failed": false, "current": true, "run": "proven"}}}),
                ),
            ),
            ("silent".into(), None),
        ]);
        let coverage = coverage(&history, reports, Instant::now() + Duration::from_secs(1));
        assert_eq!(
            coverage["ready"].as_ref().unwrap().1,
            BTreeSet::from([merge, revision])
        );
        assert_eq!(
            coverage["ready"].as_ref().unwrap().2,
            BTreeSet::from(["plangraph".into()])
        );
        assert_eq!(
            coverage["ready"].as_ref().unwrap().3["job.service"]["run"],
            "proven"
        );
        assert!(coverage["silent"].is_none());
        let unavailable = |named| {
            unavailable_hosts(named, coverage.keys().cloned().collect(), |host| {
                Ok(coverage[host].is_some())
            })
            .unwrap()
        };
        assert_eq!(
            unavailable(BTreeSet::new()).as_deref(),
            Some("host_sync_release_receipt_unavailable: silent")
        );
        assert!(unavailable(BTreeSet::from(["ready".into()])).is_none());
    }

    #[test]
    /// A failed unit must stay known when the ancestry proof cannot be made.
    fn unit_health_survives_a_revision_the_warmed_copy_cannot_compare() {
        let (known, newer) = ("a".repeat(40), "c".repeat(40));
        let history = serde_json::from_value(json!({&known:[[], null]})).unwrap();
        let health = json!({"job.service": {"failed": true}});
        let report = |revision: &str| {
            Some(
                json!({"revision": revision, "binaries": {"plangraph": "digest"},
                        "unit_health": health}),
            )
        };
        for (revision, deadline) in [
            (&newer, Instant::now() + Duration::from_secs(1)),
            (&known, Instant::now()),
        ] {
            let coverage = coverage(
                &history,
                BTreeMap::from([("ahead".into(), report(revision))]),
                deadline,
            );
            let receipt = coverage["ahead"].as_ref().unwrap();
            assert!(receipt.1.is_empty());
            assert_eq!(receipt.3, health);
        }
    }

    #[test]
    fn host_sync_close_gates_open_items_and_reuses_the_verified_landing_receipt() {
        let mut item = json!({"state": "open", "epoch": 1, "done_criteria": "Live: check"});
        let project = json!("demo");
        assert!(requires_receipt(&item, &project, &project));
        assert!(!requires_receipt(&item, &project, &json!("other")));
        item["_live_floor"] = json!(123);
        assert!(!requires_receipt(&item, &project, &project));
        let offer = json!({"source":"host-sync","landings":["a", "b"]});
        assert!(!already_recorded(&[], &item, &offer));
        let saved = json!({"verified":true,"kind":"deploy","epoch":1,
            "ref":{"source":"host-sync","landings":["b", "a"], "id":"host-sync:older"}});
        assert!(already_recorded(
            std::slice::from_ref(&saved),
            &item,
            &offer
        ));
        assert!(!already_recorded(
            &[saved],
            &item,
            &json!({"landings":["c"]})
        ));
    }
}
