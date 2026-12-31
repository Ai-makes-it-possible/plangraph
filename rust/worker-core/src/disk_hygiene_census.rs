//! Count clone targets without offering them to reclamation.
use super::{rank_slices, scan::Scan, Budget, Candidate, HygieneReport, KeptPath, Ranked};
use crate::{cleanup_policy::Policy, disk_hygiene::HygieneInventory, work_disks};
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// A target the count did not reach. Only the count was cut short, so reclamation is not partial.
const COUNT_LIMIT: &str = "count_budget";

/// Report idle clone targets using the process snapshot already taken for this pass.
pub fn count_clone_targets(
    report: &mut HygieneReport,
    state: &Path,
    roots: &[PathBuf],
    writers: &[PathBuf],
    inventory: &io::Result<HygieneInventory>,
    budget: &Budget<'_>,
) -> io::Result<()> {
    let end = (budget.start + budget.rank_for.min(budget.pass_for))
        .min((budget.clock)() + budget.refresh_for);
    let mut left = budget.discovery_entries;
    let mut permit = || {
        let room = left > 0 && (budget.clock)() < end;
        left = left.saturating_sub(1);
        room
    };
    let policy = Policy::load()?;
    let managed = work_disks::worktree_root(Path::new(""));
    let mut parents: BTreeSet<_> = writers.iter().cloned().collect();
    for root in roots {
        if root.ends_with(&managed) {
            visit_dirs(root, report, &mut permit, |project, _| {
                let review = project.join("review");
                if !review
                    .symlink_metadata()
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
                {
                    parents.insert(review);
                }
            });
        } else if root.ends_with("review") {
            parents.insert(root.clone());
        }
    }
    let now = SystemTime::now();
    let mut candidates = Vec::new();
    for root in parents {
        if policy.protects_path(&root)
            || report
                .kept
                .iter()
                .any(|row| row.reason == "root_unavailable" && root.starts_with(&row.path))
        {
            continue;
        }
        visit_dirs(&root, report, &mut permit, |tree, report| {
            if policy.protects_path(&tree)
                || !candidate_read(tree.join(".git").symlink_metadata(), &tree, report)
                    .is_some_and(|meta| meta.is_dir())
            {
                return;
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
        });
    }
    if candidates.is_empty() {
        return Ok(());
    }
    let mut scan = Scan::load(Some(state), report, true);
    let complete_inventory = inventory
        .as_ref()
        .is_ok_and(HygieneInventory::complete_for_hygiene);
    scan.order(&mut candidates, complete_inventory);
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
                Err(error) if error.kind() == io::ErrorKind::TimedOut => Some("run_budget"),
                Err(_) => Some("probe_unavailable"),
            };
            let cached = scan.unchanged(&item.path);
            // A cached size skips the measurement that takes the lease: a build may hold it now.
            let reason = reason.or_else(|| cached.and_then(|_| item.lease().err()));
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
    if complete_inventory {
        scan.advance(&rows);
    }
    super::removal::rows::keep(&mut scan, &rows, report);
    for (item, row) in rows {
        match row.reason {
            None if row.complete() || row.cached.is_some() => {
                report.counted_targets.push(KeptPath {
                    device: Some(item.identity.0),
                    path: item.path,
                    bytes: row.estimate(),
                    bytes_is_lower_bound: false,
                    reason: "counted",
                })
            }
            Some("vanished") => (),
            reason => report.keep_boundary(
                item.path,
                reason.map_or(COUNT_LIMIT, |reason| match reason {
                    "run_budget" => COUNT_LIMIT,
                    other => other,
                }),
            ),
        }
    }
    Ok(())
}

fn visit_dirs(
    root: &Path,
    report: &mut HygieneReport,
    permit: &mut impl FnMut() -> bool,
    mut visit: impl FnMut(PathBuf, &mut HygieneReport),
) {
    let Ok(entries) =
        crate::automatic_reap::validate_hand_writer_root(root).and_then(|()| fs::read_dir(root))
    else {
        report.keep_boundary(root.to_path_buf(), "root_unavailable");
        return;
    };
    for entry in entries {
        if !permit() {
            report.keep_boundary(root.to_path_buf(), COUNT_LIMIT);
            break;
        }
        let Some(entry) = candidate_read(entry, root, report) else {
            continue;
        };
        let path = entry.path();
        if candidate_read(entry.file_type(), &path, report).is_some_and(|kind| kind.is_dir()) {
            visit(path, report);
        }
    }
}

/// A disappearing candidate is harmless. Keep every other failed read visible.
fn candidate_read<T>(result: io::Result<T>, path: &Path, report: &mut HygieneReport) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            use io::ErrorKind::{NotADirectory, NotFound};
            if !matches!(error.kind(), NotFound | NotADirectory) {
                report.summary.skip_failed(path, "discovery: ", &error);
                report.keep_boundary(path.to_path_buf(), "probe_unavailable");
            }
            None
        }
    }
}
