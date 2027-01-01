//! Discover site-managed review clone parents without trusting their children.
use super::{candidate_read, HygieneReport, Policy};
use crate::work_disks::{self, CheckoutKind};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

/// Locate the review directories of configured workspaces using their placement layout.
pub(in crate::disk_hygiene) fn review_roots(
    roots: &[PathBuf],
    policy: &Policy,
    report: &mut HygieneReport,
    permit: &mut impl FnMut() -> bool,
) -> Vec<PathBuf> {
    let managed = work_disks::worktree_root(Path::new(""));
    let mut found = BTreeSet::new();
    for root in roots {
        if policy.protects_path(root) {
            continue;
        }
        if root
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(CheckoutKind::parse)
            == Some(CheckoutKind::Review)
        {
            found.insert(root.clone());
            continue;
        }
        if !root.ends_with(&managed) {
            continue;
        }
        let Some(projects) = candidate_read(fs::read_dir(root), root, report) else {
            continue;
        };
        for project in projects {
            if !permit() {
                report.keep_boundary(root.clone(), "discovery_budget");
                break;
            }
            let Some(project) = candidate_read(project, root, report) else {
                continue;
            };
            let path = project.path();
            if policy.protects_path(&path)
                || !candidate_read(project.file_type(), &path, report)
                    .is_some_and(|kind| kind.is_dir())
            {
                continue;
            }
            let Some(project) = project.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(review) = work_disks::project_root(root, &project, CheckoutKind::Review) else {
                continue;
            };
            if review.parent() != Some(path.as_path()) {
                continue;
            }
            if candidate_read(review.symlink_metadata(), &review, report)
                .is_some_and(|meta| meta.is_dir())
            {
                found.insert(review);
            }
        }
    }
    found.into_iter().collect()
}
