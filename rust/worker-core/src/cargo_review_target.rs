//! Guarded reclamation of review Cargo targets.
use super::try_exclusive_lease;
use crate::{
    cargo_pool_trim::{finished_review_target_is_idle, remove_guarded_if, same_target_directory},
    run::{record::valid_run_id, supervise::ReapedAttempt},
};
use std::{
    fs::Metadata,
    io,
    path::{Path, PathBuf},
};

/// Prefix for the adapter's private review scratch directories.
pub const REVIEW_SCRATCH_PREFIX: &str = "plangraph-claude-review-";

/// The original private Cargo target selected by the adapter for one review attempt.
#[derive(Clone)]
pub struct ReviewCargoTarget {
    state: PathBuf,
    boundary: PathBuf,
    target: PathBuf,
    original: Metadata,
}

impl ReviewCargoTarget {
    /// Return the verified target path for launch handoff.
    pub fn path(&self) -> &Path {
        &self.target
    }

    /// Reclaim a private target the launcher still owns and has never given to a reviewer.
    pub fn reclaim_before_launch(&self) -> io::Result<bool> {
        self.reclaim_owned(None, "discarded-review-cargo-target")
    }

    /// Capture the target identity before launching, under this run's private scratch boundary.
    pub fn capture(state: &Path, run_id: &str, target: &Path) -> Option<Self> {
        if !valid_run_id(run_id) {
            return None;
        }
        let state = state.canonicalize().ok()?;
        let boundary = state.join("launch").join(run_id);
        let scratch = target.parent()?;
        if scratch.parent()? != boundary
            || !scratch
                .file_name()?
                .to_str()?
                .starts_with(REVIEW_SCRATCH_PREFIX)
            || target != scratch.join("cargo-target")
            || target.canonicalize().ok()? != target
        {
            return None;
        }
        let original = target.symlink_metadata().ok()?;
        original.is_dir().then(|| Self {
            state,
            boundary,
            target: target.to_path_buf(),
            original,
        })
    }

    /// Reclaim with evidence from this attempt's supervisor or a complete host inventory.
    pub fn reclaim(&self, repo: Option<&Path>, reaped: Option<&ReapedAttempt>) -> io::Result<bool> {
        if !reaped.is_some_and(|proof| self.boundary.ends_with(proof.run_id())) {
            return reclaim_finished_review_target_for(
                &self.boundary,
                &self.target,
                &self.original,
                repo,
                Some(&self.state),
            );
        }
        self.reclaim_owned(repo, "reaped-review-cargo-target")
    }

    fn reclaim_owned(&self, repo: Option<&Path>, rule: &str) -> io::Result<bool> {
        reclaim_guarded(
            &self.boundary,
            &self.target,
            &self.original,
            (repo, Some(&self.state), rule),
            |_| true,
        )
    }
}

/// Reclaim the original directory within the boundary after checking host process references.
pub fn reclaim_finished_review_target(
    boundary: &Path,
    target: &Path,
    original: &Metadata,
) -> io::Result<bool> {
    reclaim_finished_review_target_for(boundary, target, original, None, None)
}

/// Check host references and reclaim a review target using the recorded repository and state.
pub fn reclaim_finished_review_target_for(
    boundary: &Path,
    target: &Path,
    original: &Metadata,
    repo: Option<&Path>,
    state: Option<&Path>,
) -> io::Result<bool> {
    reclaim_guarded(
        boundary,
        target,
        original,
        (repo, state, "finished-review-cargo-target"),
        finished_review_target_is_idle,
    )
}

/// Check the boundary, lease and original identity for either source of process evidence.
fn reclaim_guarded(
    boundary: &Path,
    target: &Path,
    original: &Metadata,
    journal: (Option<&Path>, Option<&Path>, &str),
    idle: impl FnOnce(&Path) -> bool,
) -> io::Result<bool> {
    match target.canonicalize() {
        Ok(path) if path == target && path != boundary && path.starts_with(boundary) => (),
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error),
    }
    let Some(_lease) = try_exclusive_lease(target)? else {
        return Ok(false);
    };
    remove_guarded_if(boundary, target, true, journal, |path| {
        idle(path) && same_target_directory(path, original)
    })
}
