//! Schedule bounded repository observations for Keeper's published merge index.
use super::{observations, python::pr_list, Object, Python, Result};
use crate::keeper_policy::merge_refresh::{order_projects, FAILED, INDEX_DEADLINE};
use std::{collections::BTreeMap, path::Path};

const DEFAULT_REFS_SECONDS: f64 = 45.;
const RELEASE_AND_PUBLISH_SECONDS: f64 = 17.;
const REPOSITORY_INDEX_SECONDS: f64 = 25.;
const CANDIDATE_WARM_SECONDS: f64 = 30.;

/// Refresh every distinct default ref before any repository starts warming evidence.
pub(super) fn refresh_defaults<'py>(
    py: &'py Python,
    scan: &Object<'py>,
    git: &Object<'py>,
    projects: &[String],
) -> Result<Object<'py>> {
    let fetch = scan.attr("_refresh_merged_default_ref")?;
    let fetched = py.dict()?;
    let mut shared = BTreeMap::new();
    let seconds = observations::timeout(py, DEFAULT_REFS_SECONDS)?;
    with_budget(py, seconds, || {
        for (position, project) in projects.iter().enumerate() {
            let name = py.text(project)?;
            let path: Option<String> = git.method("repo_path", &[&name])?.decode_json()?;
            let reference = py.decode(&git.method("repo_ref", &[&name])?)?;
            let identity = path.map(|path| {
                let path = Path::new(&path);
                (
                    path.canonicalize().unwrap_or_else(|_| path.to_owned()),
                    reference,
                )
            });
            let ok = if let Some(ok) = identity.as_ref().and_then(|key| shared.get(key)) {
                *ok
            } else {
                // Unspent time carries forward. Reserve a share for every later project.
                let left = observations::timeout(py, DEFAULT_REFS_SECONDS)?;
                let share = project_share(left, project, projects.len() - position, 20.);
                let ok = with_budget(py, share, || {
                    observations::timed(py, "default_ref", true, || {
                        fetch.call(&[git, &name], &[])?.truth()
                    })
                })?;
                if let Some(identity) = identity {
                    shared.insert(identity, ok);
                }
                ok
            };
            fetched.method("__setitem__", &[&name, &py.json(&ok)?])?;
        }
        Ok(fetched)
    })
}

/// Publish each clean index with the evidence that finished while its pin was current.
pub(super) fn warm_scan(py: &Python, scan: &Object<'_>, candidates: &Object<'_>) -> Result<()> {
    let git = scan.method("_adapter", &[&py.text("git")?])?;
    let projects = if git.truth()? {
        order_projects(git.method("scan_projects", &[])?.decode_json()?)
    } else {
        Vec::new()
    };
    let builtins = py.module("builtins")?;
    let previous = builtins.method("getattr", &[scan, &py.text("_deploy_warm")?, &py.dict()?])?;
    let warmed = py.dict()?;
    let errors = py.dict()?;
    scan.set("_warmed", &warmed)?;
    scan.set("_merge_scan_errors", &errors)?;
    scan.set("_lanes", &py.dict()?)?;
    scan.set("_deploy_warm", &py.dict()?)?;

    let fetched = refresh_defaults(py, scan, &git, &projects)?;
    observations::timed(py, "decision_snapshot", true, || {
        let budget = warm_time(py)?.min(12.);
        with_budget(py, budget, || {
            scan.method("_snapshot_landing_decisions", &[candidates])
        })
    })?;

    let mut refreshed = Vec::new();
    for project in projects {
        let name = py.text(&project)?;
        if fetched.method("__getitem__", &[&name])?.truth()? {
            refreshed.push((project, name));
        } else {
            errors.method("__setitem__", &[&name, &py.text(FAILED)?])?;
        }
    }

    // Give every refreshed repository an index window before the optional candidate reads.
    let index_window = warm_time(py)?.min(55.);
    let ready = with_budget(py, index_window, || {
        let sources = py.module("plangraph.keeper.context_sources")?;
        let read = pr_list::work_index(py, &sources.attr("work_index")?)?;
        let yes = builtins.attr("True")?;
        let mut ready = Vec::new();
        for (position, (project, name)) in refreshed.iter().enumerate() {
            let allowance = observations::timeout(py, index_window)?;
            let budget = project_share(
                allowance,
                project,
                refreshed.len() - position,
                REPOSITORY_INDEX_SECONDS,
            );
            match read_index(py, &read, &git, name, &yes, budget)? {
                Ok(index) => {
                    // Classification belongs to this generation, not the adapter's shared index.
                    let index = index.method("copy", &[])?;
                    warmed.method("__setitem__", &[name, &index])?;
                    ready.push((project, name, index));
                }
                Err(reason) => {
                    errors.method("__setitem__", &[name, &py.text(&reason)?])?;
                }
            }
        }
        Ok(ready)
    })?;
    for (position, (project, name, index)) in ready.iter().enumerate() {
        let budget = project_share(
            warm_time(py)?,
            project,
            ready.len() - position,
            CANDIDATE_WARM_SECONDS,
        );
        if budget > 0. {
            let result = with_budget(py, budget, || {
                observations::warm(py, scan, &git, name, index, candidates, &previous)
            });
            if let Err(error) = result {
                eprintln!("keeper: merge evidence warm failed project={project}: {error}");
            }
        }
    }
    Ok(())
}

/// Read a fresh index and keep a failure isolated to its registered project.
fn read_index<'py>(
    py: &'py Python,
    read: &Object<'py>,
    git: &Object<'py>,
    name: &Object<'py>,
    yes: &Object<'py>,
    budget: f64,
) -> Result<Result<Object<'py>>> {
    if budget <= 0. {
        return Ok(Err(INDEX_DEADLINE.into()));
    }
    with_budget(py, budget, || {
        observations::timed(py, "work_index", true, || {
            match read_once(py, read, git, name, yes, yes)? {
                Ok(index) => return Ok(Ok(index)),
                Err((reason, _)) if reason != pr_list::HEAD_UNAVAILABLE => return Ok(Err(reason)),
                Err(_) => {}
            }
            // A pull ref may lag behind its branch; a full read takes the head from any ref.
            let no = py.module("builtins")?.attr("False")?;
            Ok(match read_once(py, read, git, name, yes, &no)? {
                Ok(index) => Ok(index),
                Err((reason, Some(index))) if reason == pr_list::HEAD_UNAVAILABLE => {
                    Err(pr_list::named(py, git, name, &index))
                }
                Err((reason, _)) => Err(reason),
            })
        })
    })
}

/// One read of the index; a failure gives its reason, and the stale index where there is one.
fn read_once<'py>(
    py: &'py Python,
    read: &Object<'py>,
    git: &Object<'py>,
    name: &Object<'py>,
    yes: &Object<'py>,
    incremental: &Object<'py>,
) -> Result<std::result::Result<Object<'py>, (String, Option<Object<'py>>)>> {
    pr_list::take_reuse();
    let read = read.call(
        &[git, name],
        &[("fresh", yes), ("incremental", incremental)],
    );
    let reuse = pr_list::take_reuse();
    if observations::timeout(py, 1.)? <= 0. {
        return Ok(Err((INDEX_DEADLINE.into(), None)));
    }
    let index = match read {
        Ok(index) if index.truth()? => index,
        _ => return Ok(Err(("merge_index_unavailable".into(), None))),
    };
    let stale = index.method("get", &[&py.text("stale")?])?.truth()?;
    let origin_stale = index.method("get", &[&py.text("origin_stale")?])?.truth()?;
    if !stale && !origin_stale {
        if reuse == Some(pr_list::Reuse::Listed) {
            index.method("__setitem__", &[&py.text("prs_unverified")?, yes])?;
        }
        return Ok(Ok(index));
    }
    let reason: Option<String> = index.method("get", &[&py.text("reason")?])?.decode_json()?;
    // The current Git topology can still prove a landing. Leave PR coverage unknown.
    if reuse == Some(pr_list::Reuse::Empty)
        && !origin_stale
        && reason.as_deref() == Some("open PR inventory unavailable")
    {
        return Ok(Ok(index));
    }
    let reason = match reason {
        Some(reason) if reason.contains("origin fetch failed or timed out") => FAILED.into(),
        Some(reason) => reason,
        None => "merge_index_unavailable".into(),
    };
    Ok(Err((reason, Some(index))))
}

/// Reserve a share for every remaining peer and give the Keeper repository its full cap first.
fn project_share(allowance: f64, project: &str, remaining: usize, cap: f64) -> f64 {
    if project == "plangraph" {
        allowance.min(cap)
    } else {
        (allowance / remaining as f64).min(cap)
    }
}

/// Keep the receipt read and publication outside the repository warming window.
fn warm_time(py: &Python) -> Result<f64> {
    Ok((observations::timeout(py, 86_400.)? - RELEASE_AND_PUBLISH_SECONDS).max(0.))
}

/// Use Keeper's inherited deadline for the existing subprocess and worker adapters.
pub(super) fn with_budget<T>(
    py: &Python,
    seconds: f64,
    run: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let budget = py
        .module("plangraph.keeper.timing")?
        .method("io_budget", &[&py.json(&seconds)?])?;
    py.with(&budget, |_| run())
}
