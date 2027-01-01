//! Candidates from standalone writer roots and legacy temporary files.
use super::{Candidate, HygieneReport};
#[path = "disk_hygiene_review_roots.rs"]
mod review;
use crate::disk_hygiene::HYGIENE_IDLE;
use crate::{automatic_reap, cleanup_policy::Policy, idle_targets::discovery_probe};
pub(super) use review::review_roots;
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

/// Validate and sample writer roots and inspect their rebuildable output.
#[allow(clippy::too_many_arguments)]
pub(super) fn hand_writer_targets(
    roots: &[PathBuf],
    unavailable_mounts: &[PathBuf],
    review: bool,
    policy: &Policy,
    report: &mut HygieneReport,
    found: &mut Vec<Candidate>,
    permit: &mut impl FnMut() -> bool,
    now: SystemTime,
    end: Instant,
) -> Vec<PathBuf> {
    let mut sampled = Vec::new();
    for root in roots {
        if policy.protects_path(root) {
            report.keep_boundary(root.clone(), "protected_project");
            continue;
        }
        if unavailable_mounts
            .iter()
            .any(|mount| root.starts_with(mount))
            || automatic_reap::validate_hand_writer_root(root).is_err()
        {
            report.keep_boundary(root.clone(), "root_unavailable");
            continue;
        }
        sampled.push(root.clone());
        let Ok(entries) = fs::read_dir(root) else {
            report.keep_boundary(root.clone(), "root_unavailable");
            continue;
        };
        for entry in entries {
            if !permit() {
                report.keep_boundary(root.clone(), "discovery_budget");
                break;
            }
            let Some(entry) = candidate_read(entry, root, report) else {
                continue;
            };
            let tree = entry.path();
            if automatic_reap::reject_protected(&tree).is_err() || policy.protects_path(&tree) {
                report.keep_boundary(tree, "protected_project");
                continue;
            }
            let Some(kind) = candidate_read(entry.file_type(), &tree, report) else {
                continue;
            };
            if !kind.is_dir() {
                if kind.is_symlink() {
                    report.keep_boundary(tree, "symlink");
                }
                continue;
            }
            match crate::cargo_pool_trim::mount_guard(root, &tree) {
                Ok(()) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => {
                    report.keep_boundary(tree, "mount_boundary");
                    continue;
                }
            }
            match candidate_read(crate::private_targets::owned(&tree), &tree, report) {
                Some(true) => (),
                Some(false) => {
                    report.keep_boundary(tree, "ownership_unavailable");
                    continue;
                }
                None => continue,
            }
            let legacy = tree.join("rust/target");
            let git = tree.join(".git");
            let standalone = candidate_read(git.symlink_metadata(), &tree, report)
                .is_some_and(|meta| meta.is_dir());
            if !standalone {
                continue;
            }
            let Some(pending) =
                candidate_read(crate::hand_writer_output::pending(&tree), &tree, report)
            else {
                continue;
            };
            if let Some((original, parked)) = pending {
                if review && original != tree.join("target") {
                    continue;
                }
                if let Some(mut item) = candidate_read(
                    Candidate::new(parked.clone(), root.clone(), now),
                    &parked,
                    report,
                ) {
                    item.scope = tree.clone();
                    item.lease_root = if original.ends_with("node_modules") {
                        legacy
                    } else {
                        original.clone()
                    };
                    item.hand_writer = true;
                    item.hand_writer_original = Some(original);
                    found.push(item);
                }
                continue;
            }
            let modules = if !review {
                match crate::disk_hygiene::fast_worktrees::ignored_node_modules(&tree, end) {
                    Ok(paths) => paths,
                    Err(error) => {
                        report.keep_boundary(tree.clone(), git_failure(&error));
                        Vec::new()
                    }
                }
            } else {
                Vec::new()
            };
            for path in std::iter::once(tree.join("target"))
                .chain((!review).then_some(legacy.clone()))
                .chain(modules)
            {
                if !permit() {
                    report.keep_boundary(path, "discovery_budget");
                    break;
                }
                match Candidate::new(path.clone(), root.clone(), now - automatic_reap::OUTPUT) {
                    Ok(mut item) => {
                        item.scope = tree.clone();
                        item.lease_root = if path.ends_with("node_modules") {
                            legacy.clone()
                        } else {
                            path.clone()
                        };
                        item.hand_writer = true;
                        found.push(item);
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                        ) => {}
                    Err(error) => {
                        candidate_read::<()>(Err(error), &path, report);
                    }
                }
            }
        }
    }
    sampled
}

/// A disappearing candidate is harmless. Keep every other failed read visible.
fn candidate_read<T>(result: io::Result<T>, path: &Path, report: &mut HygieneReport) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            report.summary.skip_failed(path, "discovery: ", &error);
            report.keep_boundary(path.to_path_buf(), "probe_unavailable");
            None
        }
    }
}

/// Classify an unavailable Git proof without treating an exhausted step as a bad reader.
fn git_failure(error: &io::Error) -> &'static str {
    if error.kind() == io::ErrorKind::TimedOut {
        "run_budget"
    } else {
        "probe_unavailable"
    }
}

/// Require a standalone clone and entirely ignored output. A Cargo target must be tagged.
pub(super) fn hand_writer_protection(item: &Candidate, end: Instant) -> Option<&'static str> {
    let git = item.scope.join(".git");
    if !git.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return Some("unrecognized");
    }
    if let Some(original) = &item.hand_writer_original {
        if automatic_reap::reject_protected(original).is_err() {
            return Some("parked_output_protected");
        }
        return match crate::cleanup_policy::Policy::load().and_then(|policy| {
            policy.check_relocated(original, &item.path, Some(&item.scope), Some(end))
        }) {
            Ok(()) => None,
            Err(error) if error.kind() == io::ErrorKind::TimedOut => Some("run_budget"),
            Err(_) => Some("parked_output_protected"),
        };
    }
    let Some(relative) = item
        .path
        .strip_prefix(&item.scope)
        .ok()
        .and_then(Path::to_str)
    else {
        return Some("unsafe");
    };
    if matches!(relative, "target" | "rust/target")
        && !crate::private_targets::has_cache_tag(&item.path)
    {
        return Some("unrecognized");
    }
    let eligible =
        crate::main_target::standalone_checkout(&item.scope, end).and_then(|standalone| {
            if standalone {
                crate::main_target::ignored_target(&item.scope, relative, end)
            } else {
                Ok(false)
            }
        });
    match eligible {
        Ok(true) => None,
        Ok(false) => Some("unsafe"),
        Err(error) => Some(git_failure(&error)),
    }
}

/// Return the minimum age of top-level legacy scratch, preserving specialized lease rules.
pub(super) fn scratch_age(path: &Path) -> Option<Duration> {
    let name = path.file_name()?.to_str()?;
    if name.ends_with(".plangraph-lock") || crate::affected_scratch::has_lease(path) {
        return None;
    }
    let has_prefix = |prefixes: &[&str]| {
        prefixes.iter().any(|prefix| {
            name.strip_prefix(prefix)
                .is_some_and(|name| !name.is_empty())
        })
    };
    if test_scratch_name(name) && path.is_dir() {
        return test_scratch_layout(path).then_some(HYGIENE_IDLE);
    }
    if has_prefix(&["pg-", "memgraph-", "native-writer-e2e-", "alphafix-"]) {
        Some(Duration::from_secs(6 * 3600))
    } else if has_prefix(&["tmp.", "run-"]) {
        Some(Duration::from_secs(24 * 3600))
    } else {
        None
    }
}

/// Identify the temporary directory names that require a test producer layout.
fn test_scratch_name(name: &str) -> bool {
    ["pg-affected-", "pytest-", "pgtest-", ".tmp", "tmp"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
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
        if existing.contains(&path) || excluded.iter().any(|root| path.starts_with(root)) {
            continue;
        }
        let Some(age) = scratch_age(&path) else {
            if !crate::affected_scratch::has_lease(&path)
                && path.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(test_scratch_name)
            {
                keep(&path, "unrecognized");
            }
            continue;
        };
        let item = Candidate::new(path.clone(), boundary.to_owned(), now - age);
        if let Some(mut item) = discovery_probe(item, &path, &mut keep)? {
            item.legacy_scratch = true;
            item.maintenance = true;
            found.push(item);
        }
    }
    Ok(())
}

/// Recognize generated basetemp layouts or explicit producer files in the scratch tree.
fn test_scratch_layout(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    if !meta.is_dir()
        || !path
            .join(".git")
            .symlink_metadata()
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    {
        return false;
    }
    let owned_marker = |path: &Path| {
        path.symlink_metadata()
            .is_ok_and(|marker| marker.uid() == meta.uid() && (marker.is_file() || marker.is_dir()))
    };
    let mut entries_left = 64usize;
    ["affected_outcomes.py", "pg-spawnd"]
        .iter()
        .any(|name| owned_marker(&path.join(name)))
        || super::shm::pytest_run(path, || {
            let room = entries_left != 0;
            entries_left = entries_left.saturating_sub(1);
            room
        })
        || fs::read_dir(path).is_ok_and(|entries| {
            entries.flatten().take(64).any(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with("pytest-"))
                    && owned_marker(&entry.path())
            })
        })
}

/// A clone whose Git reads ran out of time waits for the next pass; it is not a broken probe.
#[test]
fn a_hand_writer_clone_out_of_time_is_kept_for_the_next_pass() {
    let tmp = tempfile::tempdir().unwrap();
    let clone = tmp.path().canonicalize().unwrap().join("writer");
    let target = clone.join("rust/target");
    fs::create_dir_all(clone.join(".git")).unwrap();
    fs::create_dir_all(&target).unwrap();
    let tag = "Signature: 8a477f597d28d172789f06886806bc55\n";
    fs::write(target.join("CACHEDIR.TAG"), tag).unwrap();
    let cutoff = std::time::SystemTime::now();
    let mut item = Candidate::new(target, clone.clone(), cutoff).unwrap();
    item.scope = clone;
    let reason = hand_writer_protection(&item, Instant::now());
    assert_eq!(reason, Some("run_budget"));
}

/// Discovery drops a vanished entry and names an inaccessible one.
#[test]
fn clone_discovery_names_unreadable_entries_only() {
    let mut report = HygieneReport::new(Duration::ZERO, true);
    let vanished = Path::new("/fixture/gone");
    let unreadable = Path::new("/fixture/closed");
    for (path, kind) in [
        (vanished, io::ErrorKind::NotFound),
        (unreadable, io::ErrorKind::PermissionDenied),
    ] {
        assert!(candidate_read::<()>(Err(kind.into()), path, &mut report).is_none());
    }
    assert_eq!(report.kept.len(), 1);
    assert_eq!(report.kept[0].path, unreadable);
    assert_eq!(report.kept[0].reason, "probe_unavailable");
}

/// A parked directory without its receipt is a discovery fault until the directory is gone.
#[test]
fn clone_discovery_names_a_missing_parked_receipt() {
    let temp = tempfile::tempdir().unwrap();
    let clone = temp.path().join("writer");
    fs::create_dir_all(crate::hand_writer_output::state_path(&clone).join("output")).unwrap();
    let mut report = HygieneReport::new(Duration::ZERO, true);
    let pending = crate::hand_writer_output::pending(&clone);
    assert!(candidate_read(pending, &clone, &mut report).is_none());
    assert_eq!(report.kept.len(), 1);
    assert_eq!(report.kept[0].path, clone);
    assert_eq!(report.kept[0].reason, "probe_unavailable");
    assert!(report.summary.skipped[0].contains("receipt"));
}
