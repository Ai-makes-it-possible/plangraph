//! Resolve per-lane observations from bounded immutable spec reads.

use super::{lookup, Object, Policy, Python, Result};
use crate::spec::prerequisite_git::{self, Inventory, Source};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Prepared {
    pub(super) policies: BTreeMap<String, Policy>,
    pins: BTreeMap<Source, String>,
    projects: BTreeMap<String, Source>,
}

pub(super) const PREFLIGHT_BUDGET: Duration = Duration::from_secs(3);

impl Prepared {
    /// Bind preflight evidence to the actual definition seen in the Store callback.
    pub(super) fn policy(&self, key: &str, link: Option<&str>) -> Policy {
        self.policies.get(key).map_or(Policy::Unavailable, |p| {
            prerequisite_git::bind(key, link, p)
        })
    }

    /// Recheck local refs without fetching or reading triplet blobs inside transactions.
    pub(super) fn pins_current(&self) -> bool {
        self.pins
            .iter()
            .all(|(source, rev)| source.tip().as_ref() == Ok(rev))
    }

    /// Check every pinned source once and isolate moved refs to their own projects.
    pub(super) fn moved_projects(&self) -> BTreeSet<&str> {
        let moved: BTreeSet<_> = self
            .pins
            .iter()
            .filter(|(source, rev)| source.tip().as_ref() != Ok(*rev))
            .map(|(source, _)| source)
            .collect();
        self.projects
            .iter()
            .filter(|(_, source)| moved.contains(source))
            .map(|(project, _)| project.as_str())
            .collect()
    }
}

/// Read the same config and work-index observation used by Keeper ready.
pub(super) fn source<'py>(
    py: &'py Python,
    git: &Object<'py>,
    project: &str,
) -> Result<Option<Source>> {
    let project = py.text(project)?;
    let sources = py.module("plangraph.keeper.context_sources")?;
    if git.value == py.module("builtins")?.attr("None")?.value {
        return Ok(None);
    }
    let Some(configured) = git
        .attr("repo_path")?
        .call_preserving_error(&[&project], || Ok(()))?
    else {
        py.clear_exception();
        return Err("configured spec repository is unavailable".into());
    };
    let Some(repo) = configured.decode_json::<Option<PathBuf>>()? else {
        return Ok(None);
    };
    let Some(index) = sources
        .attr("work_index_cached")?
        .call_preserving_error(&[git, &project], || Ok(()))?
    else {
        py.clear_exception();
        return Err("spec work index unavailable".into());
    };
    if !index.truth()? {
        return Err("spec work index unavailable".into());
    }
    let stale = lookup(py, &index, "origin_stale").and_then(|value| value.truth());
    let reference = lookup(py, &index, "ref").and_then(|value| py.decode(&value));
    match (stale, reference) {
        (Ok(false), Ok(reference)) => Ok(Some(Source { repo, reference })),
        _ => Err("spec work index unavailable".into()),
    }
}

/// Pin each repository/ref once and share object inventories across all requested keys.
pub(super) fn prepare<'py>(
    py: &'py Python,
    store: &Object<'py>,
    keys: &BTreeSet<String>,
) -> Result<Prepared> {
    prepare_before(py, store, keys, Instant::now() + PREFLIGHT_BUDGET)
}

/// Use the same deadline across preflights when readiness has to rank again.
pub(super) fn prepare_before<'py>(
    py: &'py Python,
    store: &Object<'py>,
    keys: &BTreeSet<String>,
    deadline: Instant,
) -> Result<Prepared> {
    if keys.is_empty() {
        return Ok(Prepared::default());
    }
    let git = store.method("_adapter", &[&py.text("git")?])?;
    let timing = py.module("plangraph.keeper.timing")?;
    let outside = timing.method("outside_request_lock", &[])?;
    let projects: BTreeSet<_> = keys
        .iter()
        .filter_map(|key| key.split_once(':').map(|p| p.0))
        .collect();
    let mut elapsed = Duration::ZERO;
    let prepared = py.with(&outside, |_| {
        let start = Instant::now();
        let remaining = deadline.saturating_duration_since(Instant::now());
        let budget = timing.method("io_budget", &[&py.json(&remaining.as_secs_f64())?])?;
        let result = py.with(&budget, |_| {
            let sources = projects
                .into_iter()
                .map(|project| {
                    let observation = if Instant::now() < deadline {
                        source(py, &git, project)
                    } else {
                        Err("spec work index read budget exhausted".into())
                    };
                    (project, observation)
                })
                .collect::<BTreeMap<_, _>>();
            Ok(py.native(|| read_inventories(keys, sources, deadline)))
        });
        elapsed = start.elapsed();
        result
    })?;
    let _ = super::super::request_rss::note_spec_preflight(py, &timing, elapsed);
    Ok(prepared)
}

/// Keep all packet I/O outside request locks and graph transactions.
fn read_inventories(
    keys: &BTreeSet<String>,
    sources: BTreeMap<&str, Result<Option<Source>>>,
    deadline: Instant,
) -> Prepared {
    let mut prepared = Prepared::default();
    let mut inventory = BTreeMap::new();
    for key in keys {
        let project = key.split_once(':').map_or("", |parts| parts.0);
        let observed = match sources.get(project) {
            Some(Ok(Some(source))) if Instant::now() < deadline => {
                let result = inventory.entry(source).or_insert_with(|| {
                    let rev = source.tip().map_err(|_| Policy::Unverified)?;
                    let inv = Inventory::read(&source.repo, &rev, deadline)
                        .map_err(|_| Policy::Unavailable)?;
                    prepared.pins.insert(source.clone(), rev);
                    Ok::<_, Policy>(inv)
                });
                match result {
                    Ok(inventory) => {
                        if !prepared.projects.contains_key(project) {
                            prepared.projects.insert(project.to_owned(), source.clone());
                        }
                        prerequisite_git::observe(key, inventory)
                    }
                    Err(policy) => policy.clone(),
                }
            }
            Some(Ok(None)) => Policy::Absent,
            _ => Policy::Unavailable,
        };
        prepared.policies.insert(key.clone(), observed);
    }
    prepared
}

/// An expired request budget leaves its unobserved lane without a blocking policy.
#[test]
fn expired_budget_marks_unobserved_lanes_unavailable() {
    let repo = tempfile::tempdir().unwrap();
    let source = Source {
        repo: repo.path().to_path_buf(),
        reference: "refs/heads/main".into(),
    };
    let prepared = read_inventories(
        &BTreeSet::from(["demo:LANE".into()]),
        BTreeMap::from([("demo", Ok(Some(source)))]),
        Instant::now(),
    );
    assert!(matches!(
        prepared.policy("demo:LANE", Some("docs/specs/LANE.md")),
        Policy::Unavailable
    ));
    assert!(prepared.pins.is_empty());
}
