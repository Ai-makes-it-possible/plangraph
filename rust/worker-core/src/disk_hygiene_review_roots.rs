//! Discover site-managed review clone parents without trusting their children.
use super::HygieneReport;
use crate::cleanup_policy::Policy;
use crate::work_disks::{self, CheckoutKind};
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};

/// The value of a read, or `None` after keeping the path named as unreadable.
fn read<T>(result: io::Result<T>, path: &Path, report: &mut HygieneReport) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => {
            report.keep_boundary(path.to_path_buf(), "probe_unavailable");
            None
        }
    }
}

/// Locate the review directories of configured workspaces using their placement layout.
pub(super) fn review_roots(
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
        let Some(projects) = read(fs::read_dir(root), root, report) else {
            continue;
        };
        for project in projects {
            if !permit() {
                report.keep_boundary(root.clone(), "discovery_budget");
                break;
            }
            let Some(project) = read(project, root, report) else {
                continue;
            };
            let path = project.path();
            if policy.protects_path(&path)
                || !read(project.file_type(), &path, report).is_some_and(|kind| kind.is_dir())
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
            if read(review.symlink_metadata(), &review, report).is_some_and(|meta| meta.is_dir()) {
                found.insert(review);
            }
        }
    }
    found.into_iter().collect()
}

/// The hand-writer roots followed by the review clone parents that are not among them.
pub(in crate::disk_hygiene) fn with_review_roots(
    roots: &[PathBuf],
    writers: &[PathBuf],
    (policy, report, permit): (&Policy, &mut HygieneReport, &mut impl FnMut() -> bool),
) -> Vec<PathBuf> {
    let mut all = writers.to_vec();
    let reviews = review_roots(roots, policy, report, permit);
    all.extend(reviews.into_iter().filter(|root| !writers.contains(root)));
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn review_dirs_join_the_hand_writer_roots_once() {
        let dir = tempfile::tempdir().unwrap();
        let review = dir.path().join("review");
        let other = dir.path().join("other");
        fs::create_dir(&review).unwrap();
        fs::create_dir(&other).unwrap();
        let policy = Policy::from_entries(vec![]).unwrap();
        let mut report = HygieneReport::new(Duration::ZERO, false);
        let mut permit = || true;
        let roots = [review.clone(), other.clone()];
        let writers = [other.clone()];
        let all = with_review_roots(&roots, &writers, (&policy, &mut report, &mut permit));
        assert_eq!(all, vec![other, review]);
        let again = with_review_roots(&roots, &all, (&policy, &mut report, &mut permit));
        assert_eq!(again, all);
    }
}
