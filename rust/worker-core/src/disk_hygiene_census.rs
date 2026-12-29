//! Count clone targets without offering them to reclamation.
use super::{
    display_path, rank_slices, scan::Scan, Budget, Candidate, HygieneReport, KeptPath, Ranked,
};
use crate::{cleanup_policy::Policy, disk_hygiene::HygieneInventory, work_disks};
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// Report idle clone targets using the process snapshot already taken for this pass.
pub fn count_clone_targets(
    report: &mut HygieneReport,
    state: &Path,
    roots: &[PathBuf],
    writers: &[PathBuf],
    inventory: &Result<HygieneInventory, io::ErrorKind>,
    budget: &Budget<'_>,
) -> io::Result<()> {
    let managed = work_disks::worktree_root(Path::new(""));
    let census_root = |root: &Path| root.ends_with(&managed) || root.ends_with("review");
    report.census_incomplete |= report
        .kept
        .iter()
        .any(|row| row.reason == "root_unavailable" && census_root(&row.path));
    if writers.is_empty() && !roots.iter().any(|root| census_root(root)) {
        return Ok(());
    }
    let end = (budget.start + budget.pass_for).min((budget.clock)() + budget.refresh_for);
    let room = || (budget.clock)() < end;
    if !room() {
        report.census_incomplete = true;
        return Ok(());
    }
    let mut left = budget.discovery_entries;
    let mut permit = || {
        let allowed = left > 0 && room();
        left = left.saturating_sub(1);
        allowed
    };
    let policy = Policy::load()?;
    let mut scan = Scan::load(Some(state), report, true);
    let mut listed = BTreeSet::new();
    let mut parents: BTreeSet<_> = writers.iter().cloned().collect();
    for root in roots {
        if root.ends_with(&managed) {
            listed.insert(display_path(root));
            for project in list_dirs(root, report, &mut scan, room, &mut permit) {
                if !room() {
                    report.census_incomplete = true;
                    break;
                }
                if !candidate_read(project.symlink_metadata(), &project, report)
                    .is_some_and(|meta| meta.is_dir())
                {
                    continue;
                }
                let review = project.join("review");
                if !review
                    .symlink_metadata()
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
                {
                    parents.insert(review);
                }
            }
        } else if root.ends_with("review") {
            parents.insert(root.clone());
        }
    }
    let now = SystemTime::now();
    let mut candidates = Vec::new();
    for root in parents {
        if policy.protects_path(&root) {
            continue;
        }
        listed.insert(display_path(&root));
        for tree in list_dirs(&root, report, &mut scan, room, &mut permit) {
            if !room() {
                report.census_incomplete = true;
                break;
            }
            if policy.protects_path(&tree)
                || !candidate_read(tree.symlink_metadata(), &tree, report)
                    .is_some_and(|meta| meta.is_dir())
                || !candidate_read(tree.join(".git").symlink_metadata(), &tree, report)
                    .is_some_and(|meta| meta.is_dir())
            {
                continue;
            }
            for relative in ["target", "rust/target"] {
                let path = tree.join(relative);
                if let Some(mut item) = candidate_read(
                    Candidate::new(path.clone(), root.clone(), now),
                    &path,
                    report,
                ) {
                    item.scope = tree.clone();
                    item.hand_writer = true;
                    candidates.push(item);
                }
            }
        }
    }
    if !report.census_incomplete {
        scan.retain_listings(&listed);
    }
    let complete_inventory = inventory
        .as_ref()
        .is_ok_and(HygieneInventory::complete_for_hygiene);
    scan.order(
        &mut candidates,
        complete_inventory && !report.census_incomplete,
    );
    let mut rows: Vec<_> = candidates
        .into_iter()
        .map(|item| {
            // SAFETY: geteuid has no preconditions.
            let uid = unsafe { libc::geteuid() };
            let reason = match inventory {
                _ if (budget.clock)() >= end => Some("run_budget"),
                Ok(inv) => inv
                    .pressure_block(&item.scope)
                    .or_else(|| item.safe(uid).err()),
                Err(io::ErrorKind::TimedOut) => Some("run_budget"),
                Err(_) => Some("probe_unavailable"),
            };
            let cached = if reason.is_none() {
                scan.unchanged(&item.path)
            } else {
                None
            };
            let row = Ranked {
                target: true,
                cached,
                wrapped: scan.passed(&item, true),
                reason,
                ..Ranked::default()
            };
            (item, row)
        })
        .collect();
    rank_slices(&mut rows, budget, end, false, None);
    for (item, row) in &mut rows {
        let cached = row.cached.is_some();
        // Hold the lease through publication of a cached estimate, just as a fresh walk
        // takes the lease for its reads.
        let _lease = if cached && row.reason.is_none() {
            let lease = if room() {
                item.lease()
            } else {
                Err("run_budget")
            };
            match lease {
                Ok(lease) => lease,
                Err(reason) => {
                    row.reason = Some(reason);
                    None
                }
            }
        } else {
            None
        };
        match row.reason {
            None if row.complete() || cached => report.counted_targets.push(KeptPath {
                device: Some(item.identity.0),
                path: item.path.clone(),
                bytes: row.estimate(),
                bytes_is_lower_bound: false,
                reason: if cached { "cached_estimate" } else { "counted" },
            }),
            Some("vanished") => (),
            reason => census_keep(report, item.path.clone(), reason.unwrap_or("run_budget")),
        }
    }
    if complete_inventory {
        scan.advance(&mut rows);
    }
    super::removal::rows::keep(&mut scan, &rows, report);
    Ok(())
}

/// Get the known directories and extend the listing without replaying its prefix.
fn list_dirs(
    root: &Path,
    report: &mut HygieneReport,
    scan: &mut Scan,
    room: impl Fn() -> bool,
    permit: &mut impl FnMut() -> bool,
) -> Vec<PathBuf> {
    if report
        .kept
        .iter()
        .any(|row| row.reason == "root_unavailable" && root.starts_with(&row.path))
    {
        report.census_incomplete = true;
        return Vec::new();
    }
    if !room() {
        census_keep(report, root.to_path_buf(), "discovery_budget");
        return Vec::new();
    }
    let listing = scan.listing(root);
    match crate::automatic_reap::validate_hand_writer_root(root)
        .and_then(|()| listing.extend(root, permit))
    {
        Ok(true) => (),
        Ok(false) => census_keep(report, root.to_path_buf(), "discovery_budget"),
        Err(_) => {
            *listing = Default::default();
            report.census_incomplete = true;
            report.keep_boundary(root.to_path_buf(), "root_unavailable");
            return Vec::new();
        }
    }
    listing.paths(root).collect()
}

/// Keep an uncounted path in census diagnostics, independent of cleanup progress.
fn census_keep(report: &mut HygieneReport, path: PathBuf, reason: &'static str) {
    report.census_incomplete |= matches!(
        reason,
        "run_budget" | "discovery_budget" | "probe_unavailable" | "process_inventory_unreadable"
    );
    report.census_kept.push(KeptPath {
        path,
        device: None,
        bytes: None,
        bytes_is_lower_bound: false,
        reason,
    });
}

/// A disappearing candidate is harmless. Keep every other failed read visible.
fn candidate_read<T>(result: io::Result<T>, path: &Path, report: &mut HygieneReport) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            use io::ErrorKind::{NotADirectory, NotFound};
            if !matches!(error.kind(), NotFound | NotADirectory) {
                report.summary.skip_failed(path, "discovery: ", &error);
                census_keep(report, path.to_path_buf(), "probe_unavailable");
            }
            None
        }
    }
}
