//! Supply native batch observations to the existing Keeper warming and evidence policy.
use super::{lanes, scan::with_budget, Object, Python, Result};
use crate::keeper_policy::{merged_pr_batch, refresh_observations};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(super) const LANDING_WARM_SECONDS: f64 = 8.;

/// Warm the pinned repository once and publish only completed evidence.
pub(super) fn warm<'py>(
    py: &'py Python,
    scan: &Object<'py>,
    git: &Object<'py>,
    project: &Object<'py>,
    index: &Object<'py>,
    candidates: &Object<'py>,
    previous: &Object<'py>,
) -> Result<()> {
    let keys: Vec<(String, String)> = candidates.decode_json()?;
    let deliveries = timed(py, "delivery_lookup", true, || deliveries(py, index, keys))?;
    if deliveries.is_empty() {
        return Ok(());
    }
    let ready = timed(py, "deploy_snapshot", true, || {
        with_budget(py, timeout(py, 10.)?, || {
            deployment(py, scan, git, project, index, previous)
        })
    })
    .unwrap_or_else(|error| {
        eprintln!("keeper-policy: native deployment observations unavailable: {error}");
        BTreeSet::new()
    });
    let slugs = deliveries
        .iter()
        .filter_map(|(key, _)| refresh_observations::item_id(key))
        .map(str::to_ascii_lowercase)
        .collect();
    let landing = timed(py, "landing_warm", true, || {
        with_budget(py, timeout(py, LANDING_WARM_SECONDS)?, || {
            warm_landings(py, scan, git, project, index, candidates, &deliveries)
        })
    });
    let lane = timed(py, "open_lanes", true, || {
        with_budget(py, timeout(py, 6.)?, || {
            lanes::warm(py, scan, git, project, index, &slugs)
        })
    });
    // Named revisions and uncertain indexed graphs still need Keeper's established proof.
    // Cap their combined work and leave unfinished proofs unavailable to the close.
    timed(py, "deploy_snapshot", false, || {
        with_budget(py, timeout(py, 4.)?, || {
            let mut deferred = 0;
            for (key, commits) in deliveries {
                if ready.contains(&key) {
                    continue;
                }
                if timeout(py, 1.)? <= 0. {
                    deferred += 1;
                    continue;
                }
                let key = py.text(&key)?;
                let identity = py.arguments(&[project, &key])?;
                let prior = previous.method("get", &[&identity])?;
                scan.method("_snapshot_deploy", &[&key, project, &commits, &prior])?;
            }
            if deferred > 0 {
                eprintln!(
                    "keeper: deployment proofs deferred project={} count={deferred}",
                    py.decode(project)?
                );
            }
            Ok(())
        })
    })?;
    landing.and(lane)
}

/// Select delivery facts from the pinned in-memory index with Keeper's key semantics.
fn deliveries<'py>(
    py: &'py Python,
    index: &Object<'py>,
    candidates: Vec<(String, String)>,
) -> Result<Vec<(String, Object<'py>)>> {
    let indexed = py
        .module("plangraph.keeper.context_sources")?
        .attr("indexed_work")?;
    let none = py.module("builtins")?.attr("None")?;
    let commits_key = py.text("commits")?;
    let mut deliveries = Vec::new();
    for (key, _) in candidates {
        let result = indexed.call(&[index, &py.text(&key)?], &[("limit", &none)])?;
        let commits = result.method("__getitem__", &[&commits_key])?;
        if commits.truth()? {
            deliveries.push((key, commits));
        }
    }
    Ok(deliveries)
}

/// Warm the diff and forge observations for each distinct landing in this generation.
fn warm_landings<'py>(
    py: &'py Python,
    scan: &Object<'py>,
    git: &Object<'py>,
    project: &Object<'py>,
    index: &Object<'py>,
    candidates: &Object<'py>,
    deliveries: &[(String, Object<'py>)],
) -> Result<()> {
    let mut seen = BTreeSet::new();
    let mut commits = Vec::new();
    let mut landed = Vec::new();
    for (key, work) in deliveries {
        let work = work.decode_json::<Vec<Value>>()?;
        landed.push((key.clone(), work.clone()));
        for commit in work {
            let sha = commit["merge"]["sha"]
                .as_str()
                .or_else(|| commit["sha"].as_str());
            if sha.is_some_and(|sha| seen.insert(sha.to_owned())) {
                commits.push(commit);
            }
        }
    }
    py.warm_delivery_classes(scan, git, project, index, &seen)?;
    py.warm_done_facts(git, project, index, &landed)?;
    let commits = py.json(&commits)?;
    let ci = scan.method("_adapter", &[&py.text("ci")?])?;
    let forge = timed(py, "merged_pr_for", false, || {
        pull_requests(py, scan, &ci, git, project, index, candidates)
    })
    .unwrap_or_else(|error| {
        eprintln!("keeper-policy: native forge observations unavailable: {error}");
        None
    });
    let Some(lookup) = forge else {
        scan.method("_warm_landings", &[project, &commits])?;
        return Ok(());
    };
    ci.set("merged_pr_for", &lookup)?;
    let result = scan.method("_warm_landings", &[project, &commits]);
    ci.delete("merged_pr_for")?;
    result.map(|_| ())
}

/// Publish batch proofs directly in Keeper's frozen format, including reusable proofs.
fn deployment<'py>(
    py: &'py Python,
    scan: &Object<'py>,
    git: &Object<'py>,
    project: &Object<'py>,
    index: &Object<'py>,
    previous: &Object<'py>,
) -> Result<BTreeSet<String>> {
    let (adapter, adapter_fields) = adapter_shape(py, git)?;
    let repo = git.method("repo_path", &[project])?;
    let project_name = py.decode(project)?;
    let fields = |field| index.method("get", &[&py.text(field)?]);
    let request: refresh_observations::Request = from_facts(json!({
        "repo": repo.decode_json::<Value>()?,
        "project": project_name,
        "head": fields("target")?.decode_json::<Value>()?,
        "adapter": adapter, "adapter_fields": adapter_fields,
        "history": encode_sets(py, &fields("merged_history")?)?,
        "trailed": encode_sets(py, &fields("trailed")?)?,
        "commits": fields("commits")?.decode_json::<Value>()?,
        "order": fields("order")?.decode_json::<Value>()?,
        "items": encode_sets(py, &scan.attr("_deploy_inputs")?)?,
        "previous": pairs(py, previous)?,
        "timeout_seconds": timeout(py, 15.)?,
    }))?;
    let result = py.native(|| request.observe(false));
    let mut ready = BTreeSet::new();
    if let Some(deployments) = result["deployments"].as_object() {
        let warmed = scan.attr("_deploy_warm")?;
        let named = scan.attr("_named_landings")?;
        let tip = fields("target")?;
        let none = py.module("builtins")?.attr("None")?;
        for (key, answer) in deployments {
            let item = py.text(key)?;
            let identity = py.arguments(&[project, &item])?;
            warmed.method("__setitem__", &[&identity, &parse(py, answer)?])?;
            named.method("__setitem__", &[&py.arguments(&[&item, &tip])?, &none])?;
            ready.insert(key.to_owned());
        }
    }
    Ok(ready)
}

/// Bind the forge cache to the exact project, merge SHA and default ref.
fn pull_requests<'py>(
    py: &'py Python,
    scan: &Object<'py>,
    ci: &Object<'py>,
    git: &Object<'py>,
    project: &Object<'py>,
    index: &Object<'py>,
    candidates: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let (adapter, adapter_fields) = adapter_shape(py, ci)?;
    if adapter != "plangraph.keeper.evidence_ci.CIAdapter" {
        return Ok(None);
    }
    let candidates: Vec<(String, String)> = candidates.decode_json()?;
    let reference = git.method("repo_ref", &[project])?;
    let request: merged_pr_batch::Request = from_facts(json!({
        "project": py.decode(project)?,
        "target_ref": reference.decode_json::<Value>()?,
        "adapter": adapter, "adapter_fields": adapter_fields,
        "mode": ci.method("mode", &[project])?.decode_json::<Value>()?,
        "gh": ci.attr("_gh")?.decode_json::<Value>()?,
        "git": ci.attr("_git")?.decode_json::<Value>()?,
        "keys": candidates.into_iter().map(|(key, _)| key).collect::<Vec<_>>(),
        "commits": index.method("get", &[&py.text("commits")?])?.decode_json::<Value>()?,
        "cached": pairs(py, &scan.attr("_landings")?)?,
        "now": scan.method("now", &[])?.decode_json::<Value>()?,
        "miss_seconds": scan.attr("_LANDING_MISS_S")?.decode_json::<Value>()?,
        "timeout_seconds": timeout(py, 10.)?,
    }))?;
    let report = py.native(|| request.read());
    let Some(observations) = report["observations"]
        .as_object()
        .filter(|answers| !answers.is_empty())
    else {
        return Ok(None);
    };
    let values = py.dict()?;
    for (sha, record) in observations {
        let key = py.arguments(&[project, &py.text(sha)?, &reference])?;
        values.method("__setitem__", &[&key, &parse(py, record)?])?;
    }
    Ok(Some(py.batch_lookup(&ci.attr("merged_pr_for")?, &values)?))
}

fn adapter_shape(py: &Python, adapter: &Object<'_>) -> Result<(String, Value)> {
    let builtins = py.module("builtins")?;
    let kind = builtins.method("type", &[adapter])?;
    let name = format!(
        "{}.{}",
        py.decode(&kind.attr("__module__")?)?,
        py.decode(&kind.attr("__qualname__")?)?
    );
    let fields = builtins.method("getattr", &[adapter, &py.text("__dict__")?, &py.dict()?])?;
    Ok((name, builtins.method("list", &[&fields])?.decode_json()?))
}

/// Record a native observation in the active generation when called by the builder.
pub(super) fn timed<T>(
    py: &Python,
    name: &str,
    attempt: bool,
    read: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let refresh = py
        .module("plangraph.keeper.timing")?
        .method("merge_refresh_timing", &[])?;
    if !refresh.truth()? {
        return read();
    }
    let stage = refresh
        .attr("stage")?
        .call(&[&py.text(name)?], &[("attempt", &py.json(&attempt)?)])?;
    py.with(&stage, |_| read())
}

/// Sample the current Keeper I/O deadline without extending an outer budget.
pub(super) fn timeout(py: &Python, seconds: f64) -> Result<f64> {
    py.module("plangraph.keeper.timing")?
        .method("io_timeout", &[&py.json(&seconds)?])?
        .decode_json()
}

fn pairs(py: &Python, mapping: &Object<'_>) -> Result<Value> {
    encode_sets(
        py,
        &py.module("builtins")?
            .method("list", &[&mapping.method("items", &[])?])?,
    )
}

fn encode_sets(py: &Python, value: &Object<'_>) -> Result<Value> {
    let encode = py.module("json")?.attr("dumps")?;
    let text = encode.call(
        &[value],
        &[("default", &py.module("builtins")?.attr("list")?)],
    )?;
    serde_json::from_str(&py.decode(&text)?)
        .map_err(|error| format!("invalid Keeper batch input: {error}"))
}

fn parse<'py>(py: &'py Python, value: &Value) -> Result<Object<'py>> {
    py.module("json")?
        .method("loads", &[&py.text(&value.to_string())?])
}

fn from_facts<T: serde::de::DeserializeOwned>(facts: Value) -> Result<T> {
    serde_json::from_value(facts).map_err(|error| format!("invalid Keeper batch facts: {error}"))
}
