//! Candidates from standalone writer roots and legacy temporary files.
use super::{Candidate, HygieneReport, IDLE_SCRATCH};
use crate::{automatic_reap, cleanup_policy::Policy, idle_targets::discovery_probe};
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

/// Discover only a standard Cargo cache within each direct standalone checkout.
pub(super) fn hand_writer_targets(
    roots: &[PathBuf],
    unavailable_mounts: &[PathBuf],
    policy: &Policy,
    report: &mut HygieneReport,
    found: &mut Vec<Candidate>,
    permit: &mut impl FnMut() -> bool,
    now: SystemTime,
) -> Vec<PathBuf> {
    let mut sampled = Vec::new();
    for root in roots {
        if unavailable_mounts
            .iter()
            .any(|mount| root.starts_with(mount))
            || automatic_reap::validate_hand_writer_root(root).is_err()
        {
            report.keep_boundary(root.clone(), "root_unavailable");
            continue;
        }
        sampled.push(root.clone());
        if policy.protects_path(root) {
            report.keep_boundary(root.clone(), "protected_project");
            continue;
        }
        let Ok(entries) = fs::read_dir(root) else {
            report.keep_boundary(root.clone(), "root_unavailable");
            continue;
        };
        for entry in entries {
            if !permit() {
                report.keep_boundary(root.clone(), "discovery_budget");
                break;
            }
            let Ok(entry) = entry else {
                report.keep_boundary(root.clone(), "probe_unavailable");
                continue;
            };
            let tree = entry.path();
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                report.keep_boundary(tree, "unsafe");
                continue;
            }
            let target = tree.join("rust/target");
            match Candidate::new(target.clone(), root.clone(), now - IDLE_SCRATCH) {
                Ok(mut item) => {
                    item.scope = tree;
                    item.hand_writer = true;
                    found.push(item);
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => report.keep_boundary(target, "probe_unavailable"),
            }
        }
    }
    sampled
}

/// Require a standalone clone and a tagged, entirely ignored standard Cargo directory.
pub(super) fn hand_writer_protection(item: &Candidate, end: Instant) -> Option<&'static str> {
    let git = item.scope.join(".git");
    if !git.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return Some("unrecognized");
    }
    if !crate::private_targets::has_cache_tag(&item.path) {
        return Some("unrecognized");
    }
    let eligible =
        crate::main_target::standalone_checkout(&item.scope, end).and_then(|standalone| {
            if standalone {
                crate::main_target::ignored_rust_target(&item.scope, end)
            } else {
                Ok(false)
            }
        });
    match eligible {
        Ok(true) => None,
        Ok(false) => Some("unsafe"),
        Err(_) => Some("probe_unavailable"),
    }
}

/// Keep the selector's special age and fixture privileges for directories with a lease.
pub(super) fn uses_selector_lease(path: &Path) -> bool {
    crate::affected_scratch::is_run(path)
        && !path.join(".lease").symlink_metadata().is_err_and(|error| {
            matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            )
        })
}

/// Return the minimum age of top-level legacy scratch, preserving specialized lease rules.
pub(super) fn scratch_age(path: &Path) -> Option<Duration> {
    let name = path.file_name()?.to_str()?;
    if name.ends_with(".plangraph-lock") || uses_selector_lease(path) {
        return None;
    }
    let has_prefix = |prefixes: &[&str]| {
        prefixes.iter().any(|prefix| {
            name.strip_prefix(prefix)
                .is_some_and(|name| !name.is_empty())
        })
    };
    if has_prefix(&["pg-", "memgraph-", "native-writer-e2e-", "alphafix-"]) {
        Some(Duration::from_secs(6 * 3600))
    } else if has_prefix(&["tmp.", "run-"]) {
        Some(Duration::from_secs(24 * 3600))
    } else {
        None
    }
}

/// Apply the age floor even during pressure and preserve stronger proofs for known caches.
pub(super) fn legacy_scratch(
    boundary: &Path,
    excluded: &[PathBuf],
    report: &mut HygieneReport,
    found: &mut Vec<Candidate>,
    permit: &mut impl FnMut() -> bool,
    now: SystemTime,
) -> io::Result<()> {
    let existing = found
        .iter()
        .map(|item| item.path.clone())
        .collect::<BTreeSet<_>>();
    let mut keep = |path: &Path, reason| report.keep_boundary(path.to_path_buf(), reason);
    let entries = discovery_probe(fs::read_dir(boundary), boundary, &mut keep)?;
    for entry in entries.into_iter().flatten() {
        if !permit() {
            keep(boundary, "discovery_budget");
            break;
        }
        let Some(entry) = discovery_probe(entry, boundary, &mut keep)? else {
            continue;
        };
        let path = entry.path();
        let Some(age) = scratch_age(&path) else {
            continue;
        };
        if existing.contains(&path) || excluded.iter().any(|root| path.starts_with(root)) {
            continue;
        }
        let item = Candidate::new(path.clone(), boundary.to_owned(), now - age);
        if let Some(mut item) = discovery_probe(item, &path, &mut keep)? {
            item.legacy_scratch = true;
            item.maintenance = true;
            found.push(item);
        }
    }
    Ok(())
}
