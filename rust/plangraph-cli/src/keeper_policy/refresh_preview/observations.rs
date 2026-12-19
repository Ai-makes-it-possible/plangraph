//! Supply native batch observations to the existing Keeper warming and evidence policy.
use super::{Object, Python, Result};
use crate::keeper_policy::{merged_pr_batch, refresh_observations};
use serde_json::{json, Value};

/// Prepare disposable observations, then invoke Keeper's original candidate warmer.
pub(super) fn warm<'py>(
    py: &'py Python,
    scan: &Object<'py>,
    original: &Object<'py>,
    args: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let git = args.tuple_at(0)?;
    let project = args.tuple_at(1)?;
    let index = args.tuple_at(2)?;
    let candidates = args.tuple_at(3)?;
    let previous = args.tuple_at(4)?;
    if !candidates.truth()? {
        return original
            .call_preserving_error(&[&git, &project, &index, &candidates, &previous], || Ok(()));
    }
    let prepared = timed(py, "deploy_snapshot", false, || {
        deployment(py, scan, &git, &project, &index, &previous)
    });
    let prepared = match &prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            eprintln!("keeper-policy: native deployment observations unavailable: {error}");
            &previous
        }
    };
    let ci = scan.method("_adapter", &[&py.text("ci")?])?;
    let forge = timed(py, "landing_warm", false, || {
        timed(py, "merged_pr_for", false, || {
            pull_requests(py, scan, &ci, &git, &project, &index, &candidates)
        })
    })
    .unwrap_or_else(|error| {
        eprintln!("keeper-policy: native forge observations unavailable: {error}");
        None
    });
    let Some(lookup) = forge else {
        return original
            .call_preserving_error(&[&git, &project, &index, &candidates, prepared], || Ok(()));
    };
    ci.set("merged_pr_for", &lookup)?;
    // The batch only overlays the class method. Keeper joins every reader before removing it.
    original.call_preserving_error(&[&git, &project, &index, &candidates, prepared], || {
        ci.delete("merged_pr_for")
    })
}

/// Seed exact immutable answers using the baseline Keeper cache and prior-record formats.
fn deployment<'py>(
    py: &'py Python,
    scan: &Object<'py>,
    git: &Object<'py>,
    project: &Object<'py>,
    index: &Object<'py>,
    previous: &Object<'py>,
) -> Result<Object<'py>> {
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
    let result = py.native(|| request.read());
    if let Some(ancestry) = result["ancestry"]
        .as_object()
        .filter(|answers| !answers.is_empty())
    {
        let cache = py
            .module("plangraph.keeper.context_sources")?
            .method("_pure_cache", &[git])?;
        for (identity, answer) in ancestry {
            let Some((path, command)) = identity.split_once('\0') else {
                continue;
            };
            let arguments = command
                .split('\0')
                .map(|part| py.text(part))
                .collect::<Result<Vec<_>>>()?;
            let arguments = py.arguments(&arguments.iter().collect::<Vec<_>>())?;
            let key = py.arguments(&[&py.text(path)?, &arguments])?;
            let answer = parse(py, answer)?;
            let tuple = py.module("builtins")?.method("tuple", &[&answer])?;
            cache.method("__setitem__", &[&key, &tuple])?;
            cache.method("move_to_end", &[&key])?;
        }
        let size: usize = cache.method("__len__", &[])?.decode_json()?;
        let no = py.module("builtins")?.attr("False")?;
        for _ in 40_000..size {
            cache.attr("popitem")?.call(&[], &[("last", &no)])?;
        }
    }
    let seeded = previous.method("copy", &[])?;
    if let Some(deployments) = result["deployments"].as_object() {
        for (key, answer) in deployments {
            let key = py.arguments(&[project, &py.text(key)?])?;
            seeded.method("__setitem__", &[&key, &parse(py, answer)?])?;
        }
    }
    Ok(seeded)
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
