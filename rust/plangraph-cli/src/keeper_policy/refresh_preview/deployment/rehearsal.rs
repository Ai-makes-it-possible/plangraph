//! Read-only Keeper deployment and graph rehearsal.
use super::super as refresh;
use super::admin::{admin_python, backup_database, load_config, MigrationDatabase};
use std::path::Path;

/// Verify a backup before reporting close and readiness deltas from the authorized copy.
pub(crate) fn rehearse(
    config_path: &Path,
    close_keys: &Path,
    dsn_file: &Path,
    backup_dsn_file: &Path,
) -> refresh::Result<serde_json::Value> {
    use crate::merge_close::named::Request;
    use refresh::{daemon::named, repos, Session};
    use serde_json::{json, Value};
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs,
        time::Instant,
    };

    let request = serde_json::from_slice::<Request>(
        &fs::read(close_keys).map_err(|_| "cannot read the approved close keys file")?,
    )
    .map_err(|_| "invalid approved close keys file")?
    .validate()?;
    if request.apply || request.decision.is_none() {
        return Err("rehearsal requires apply=false and the named grant".into());
    }
    let mut raw: Value = serde_json::from_slice(
        &fs::read(config_path).map_err(|_| "cannot read rehearsal Keeper configuration")?,
    )
    .map_err(|_| "invalid rehearsal Keeper configuration")?;
    let scratch = tempfile::tempdir().map_err(|_| "cannot create rehearsal Git workspace")?;
    repos::Repositories::new(scratch.path()).project(&mut raw)?;
    let py = admin_python()?;
    let cfg = load_config(&py, config_path)?;
    let database = MigrationDatabase::connect(&py, &cfg, dsn_file, backup_dsn_file)?;
    let destination =
        tempfile::tempdir().map_err(|_| "cannot create rehearsal backup directory")?;
    let verified = backup_database(&database, destination.path());
    let cleanup = destination
        .close()
        .map_err(|_| "cannot remove rehearsal backup directory");
    verified?;
    cleanup?;
    drop(database);
    py.bind_claim_landings()?;
    py.bind_delivery_gate()?;
    let session = Session::new(&py, config_path, &raw)?;
    let principal = py.module("plangraph.keeper.auth")?.method(
        "Principal",
        &[
            &py.text("system")?,
            &py.text("system")?,
            &py.json(&Vec::<String>::new())?,
            &session.none,
        ],
    )?;
    session.server.set("system", &principal)?;
    let reader = session.server.attr("read_store")?;
    let yes = py.module("builtins")?.attr("True")?;
    let read_store = || reader.call(&[], &[("defer_audit", &yes)]);
    let read_ready = |store: &refresh::Object<'_>,
                      limit: &refresh::Object<'_>|
     -> refresh::Result<(BTreeSet<String>, u128)> {
        let started = Instant::now();
        let result: Value = store
            .attr("ready_data")?
            .call(&[&principal], &[("n", limit)])?
            .decode_json()?;
        let elapsed = started.elapsed().as_micros();
        let ready = result["items"]
            .as_array()
            .ok_or("Keeper ready omitted its items")?;
        let keys = ready
            .iter()
            .filter_map(|r| r["key"].as_str().map(str::to_owned))
            .collect();
        Ok((keys, elapsed))
    };
    let limit = py.int(10)?;
    let benchmark = |store: &refresh::Object<'_>| -> refresh::Result<u128> {
        read_ready(store, &limit)?;
        let mut samples = Vec::with_capacity(5);
        for _ in 0..5 {
            samples.push(read_ready(store, &limit)?.1);
        }
        samples.sort_unstable();
        Ok(samples[2])
    };
    let baseline_us = py.with(&read_store()?, |store| benchmark(&store))?;
    py.bind_deployment()?;
    let native_us = py.with(&read_store()?, |store| benchmark(&store))?;
    let (items, before_ready, before_us, edge_readback, installed, before_deploy) =
        py.with(&read_store()?, |store| {
            use refresh::python::deployment::{
                installed, rehearsal_projection, requirement_overlay,
            };
            let items: Vec<Value> = store.method("_all_items", &[])?.decode_json()?;
            let (ready, micros) = read_ready(&store, &session.none)?;
            Ok((
                items,
                ready,
                micros,
                requirement_overlay(&py, &store)?,
                installed(&py, &store)?,
                rehearsal_projection(&py, &store)?,
            ))
        })?;
    session
        .server
        .attr("store")?
        .set("_native_deployment_rehearsal", &yes)?;
    let lock = session.server.attr("lock")?;
    let guard = py
        .module("plangraph.keeper.timing")?
        .method("lock_scope", &[&lock, &py.text("deployment_rehearsal")?])?;
    let proof: Value = py.with(&guard, |_| {
        named::control(&py, &session.server, &py.json(&request)?)?.decode_json()
    })?;
    if proof["scan"] != "ready" {
        return Err(format!("named rehearsal refused: {}", proof["reason"]));
    }
    let closing: BTreeMap<_, _> = proof["rows"]
        .as_array()
        .ok_or("named rehearsal omitted results")?
        .iter()
        .filter(|r| r["action"] == "would-close")
        .filter_map(|r| Some((r["key"].as_str()?, r)))
        .collect();
    let mut counts = BTreeMap::<String, BTreeMap<String, usize>>::new();
    let mut after_counts = counts.clone();
    let mut keys = BTreeMap::<String, Vec<String>>::new();
    let mut simulated = items.clone();
    let mut deploy_counts_before = BTreeMap::<String, DeploymentCounts>::new();
    let mut deploy_counts_after = deploy_counts_before.clone();
    for item in &mut simulated {
        let (Some(project), Some(key), Some(state)) = (
            item["project"].as_str(),
            item["key"].as_str(),
            item["state"].as_str(),
        ) else {
            return Err("invalid rehearsal item".into());
        };
        *counts
            .entry(project.to_owned())
            .or_default()
            .entry(state.to_owned())
            .or_default() += 1;
        let next_state = if closing.contains_key(key) {
            keys.entry(project.to_owned())
                .or_default()
                .push(key.to_owned());
            "done"
        } else {
            state
        };
        *after_counts
            .entry(project.to_owned())
            .or_default()
            .entry(next_state.to_owned())
            .or_default() += 1;
        if state == "done" {
            deploy_counts_before
                .entry(project.to_owned())
                .or_default()
                .record(&before_deploy[key]);
        }
        if next_state == "done" {
            let deployment = closing
                .get(key)
                .map_or(&before_deploy[key], |row| &row["deployment"]);
            deploy_counts_after
                .entry(project.to_owned())
                .or_default()
                .record(deployment);
            item["state"] = json!("done");
        }
    }
    let (after_ready, after_us) = py.with(&read_store()?, |store| {
        store.set("_all_items", &py.select_page(&py.json(&simulated)?)?)?;
        read_ready(&store, &session.none)
    })?;
    let mut newly_ready = BTreeMap::<String, Vec<String>>::new();
    for row in &items {
        if let (Some(project), Some(key)) = (row["project"].as_str(), row["key"].as_str()) {
            let loses_a_blocker = row["depends_on"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .any(|dep| closing.contains_key(dep));
            if row["kind"] == "lane"
                && loses_a_blocker
                && after_ready.contains(key)
                && !before_ready.contains(key)
            {
                newly_ready
                    .entry(project.to_owned())
                    .or_default()
                    .push(key.to_owned());
            }
        }
    }
    let would_close_count: BTreeMap<_, _> = keys
        .iter()
        .map(|(project, keys)| (project, keys.len()))
        .collect();
    let dependency_ready_count: BTreeMap<_, _> = newly_ready
        .iter()
        .map(|(project, keys)| (project, keys.len()))
        .collect();
    Ok(
        json!({"migration": crate::keeper_deployment_schema::VERSION,
        "native_schema_installed": installed, "counts_before": counts, "counts_after": after_counts,
        "deploy_counts_before": deploy_counts_before, "deploy_counts_after": deploy_counts_after,
        "would_close": keys, "would_close_count": would_close_count,
        "dependency_ready": newly_ready, "dependency_ready_count": dependency_ready_count,
        "deployed_edges": edge_readback,
        "ready_baseline_us": baseline_us, "ready_native_us": native_us,
        "ready_before_us": before_us, "ready_after_us": after_us,
        "ready_within_10_percent": (items.len() == 6000).then_some(native_us * 10 <= baseline_us * 11),
        "items":items.len(), "named_report":proof}),
    )
}

#[derive(Clone, Default, serde::Serialize)]
struct DeploymentCounts {
    dispositions: std::collections::BTreeMap<String, usize>,
    outstanding_items: usize,
    outstanding_pairs: usize,
}

impl DeploymentCounts {
    /// Count historical unknowns without counting them as outstanding installation.
    fn record(&mut self, deployment: &serde_json::Value) {
        let disposition = deployment["disposition"].as_str().unwrap_or("unknown");
        *self.dispositions.entry(disposition.to_owned()).or_default() += 1;
        if disposition == "pending" {
            let pairs = deployment["duties"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|pair| {
                    pair["disposition"]
                        .as_str()
                        .is_none_or(|state| state == "pending")
                })
                .count();
            self.outstanding_items += usize::from(pairs > 0);
            self.outstanding_pairs += pairs;
        }
    }
}
