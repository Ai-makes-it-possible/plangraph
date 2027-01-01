//! The native writer's ready publication and handoff, independent of the legacy train runner.
#[path = "native_batch_landing_forge.rs"]
mod forge;
#[cfg(test)]
#[path = "native_batch_landing_tests.rs"]
mod tests;
#[path = "native_batch_landing_vote.rs"]
mod vote;

use crate::step_runner_shell::CommandRunner;
use pg_worker_core::{
    batch_steps::{CiClass, Classification, Push},
    lockfile::{self, LockGuard},
    run::{
        chain_record::{self, Admission, Common, Landing, Receipt, Step, Vote},
        record::run_dir,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

/// Live authority supplied by the admitted native supervisor at the integration boundary.
pub trait LandingAuthority {
    /// Confirm the current claim, run binding and exact admitted item revisions.
    fn confirm_claim(&mut self, admission: &Receipt<Admission>) -> Result<(), String>;
    /// Recheck each counted seat's stored answer, scope and independent serving witness.
    fn confirm_independent_vote(&mut self, vote: &Receipt<Vote>) -> Result<(), String>;
    /// Confirm the complete done-point proof file of an admitted item on the exact head.
    fn confirm_proof(&mut self, admission: &Receipt<Admission>, head: &str) -> Result<(), String>;
    /// Confirm the green record of the tests of the exact head.
    fn confirm_tests(&mut self, head: &str) -> Result<(), String>;
}

/// The runner's checked basis and commit trailers for the admitted lane.
pub struct Scope<'a> {
    pub run: &'a str,
    pub repo: &'a str,
    pub branch: &'a str,
    pub head: &'a str,
    /// The commit the accepted review read; an ancestor of `head` when only `done.d/` files follow.
    pub read: &'a str,
    /// The checkout that holds both commits.
    pub root: &'a Path,
    pub basis: &'a Value,
    pub trailers: &'a [&'a str],
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Publication {
    vote: Common,
    branch: String,
    head: String,
    body: String,
}

impl Publication {
    /// GitHub repository slugs are case-insensitive.
    fn same_repo(&self, value: &Value) -> bool {
        value
            .as_str()
            .is_some_and(|repo| repo.eq_ignore_ascii_case(&self.vote.repository))
    }
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct Ready {
    publication: Publication,
    pr: Option<u64>,
}

impl Step for Ready {
    const FILE: &'static str = "batch-ready-publication.json";
    const GOOD: &'static [&'static str] = &["creating", "ready"];
}

#[derive(Deserialize, PartialEq, Serialize)]
struct Handoff {
    publication: Publication,
    pr: u64,
    ci_run: u64,
    ci_attempt: u32,
    since: chrono::DateTime<chrono::Utc>,
}

impl Step for Handoff {
    const FILE: &'static str = "batch-landing-handover.json";
    const GOOD: &'static [&'static str] = &["handed over"];
}

impl Handoff {
    /// Reuse the saved time only for a replay of the same green attempt.
    fn bind(
        publication: Publication,
        pr: u64,
        ci: &CiClass,
        previous: Option<Self>,
    ) -> Result<Self, String> {
        if pr == 0
            || ci.run == 0
            || ci.attempt == 0
            || !matches!(ci.classification, Classification::Green)
        {
            return Err("writer handoff needs the recorded green CI attempt".into());
        }
        let since = previous
            .as_ref()
            .map_or_else(chrono::Utc::now, |row| row.since);
        let handoff = Self {
            publication,
            pr,
            ci_run: ci.run,
            ci_attempt: ci.attempt,
            since,
        };
        if previous.is_some_and(|previous| previous != handoff) {
            return Err(
                "recorded writer handoff names a different publication or CI attempt".into(),
            );
        }
        Ok(handoff)
    }

    /// Project the exact branch and CI checkpoint onto the base landing schema.
    fn receipt(&self) -> Receipt<Landing> {
        let mut common = self.publication.vote.clone();
        common.time = self.since;
        common.state = "handed over".into();
        common.attempt = 1;
        Receipt {
            common,
            detail: Landing {
                number: self.pr,
                reviewed_head: self.publication.head.clone(),
                merge_run_id: None,
                merge_commit: None,
                merge_time: None,
                since: self.since,
            },
        }
    }
}

/// An admitted handoff whose latest accepted vote and live authority are rechecked at each effect.
pub struct NativeBatchLanding {
    state: PathBuf,
    admission: Receipt<Admission>,
    vote: Receipt<Vote>,
    publication: Publication,
}

impl NativeBatchLanding {
    /// Read the authoritative chain receipts and match them to the runner's checked scope.
    pub fn open(state: &Path, scope: &Scope<'_>) -> Result<Self, String> {
        let admission: Receipt<Admission> =
            read(state, scope.run)?.ok_or("launcher admission missing")?;
        let vote = vote::bound_vote(
            read(state, scope.run)?,
            &admission.common,
            scope.basis,
            scope.read,
        )?;
        pg_worker_core::publication_gate::carried(scope.root, scope.read, scope.head)?;
        let publication = vote::publication(scope, &admission, &vote)?;
        Ok(Self {
            state: state.into(),
            admission,
            vote,
            publication,
        })
    }

    /// Serialize publication and handover retries for the same admitted run.
    fn lock(&self) -> Result<LockGuard, String> {
        let dir = run_dir(&self.state, &self.publication.vote.writer_run_id)
            .map_err(|error| error.to_string())?;
        lockfile::lock_private(&dir.join("batch-landing.lock"), Duration::from_secs(3))
            .map_err(|error| error.to_string())
    }

    /// Refuse a moved receipt or revoked live authority before using the checked scope.
    fn confirm(&self, authority: &mut impl LandingAuthority) -> Result<(), String> {
        self.confirm_receipts()?;
        authority.confirm_claim(&self.admission)?;
        pg_worker_core::publication_gate::require(pg_worker_core::publication_gate::Evidence {
            proof: authority.confirm_proof(&self.admission, &self.publication.head),
            review: authority.confirm_independent_vote(&self.vote),
            tests: authority.confirm_tests(&self.publication.head),
        })?;
        self.confirm_receipts()
    }

    /// Detect receipt replacement around the live authority checks.
    fn confirm_receipts(&self) -> Result<(), String> {
        let run = &self.publication.vote.writer_run_id;
        if read::<Admission>(&self.state, run)?.as_ref() != Some(&self.admission)
            || read::<Vote>(&self.state, run)?.as_ref() != Some(&self.vote)
        {
            return Err("admission or accepted vote changed during writer landing".into());
        }
        Ok(())
    }

    /// Compare the full saved publication before treating a PR or create intent as ours.
    fn ready(&self) -> Result<Option<Receipt<Ready>>, String> {
        let saved = read::<Ready>(&self.state, &self.publication.vote.writer_run_id)?;
        if saved.as_ref().is_some_and(|row| {
            let valid = match (row.detail.pr, row.common.attempt) {
                (None, 1) => true,
                (Some(pr), 1 | 2) => pr > 0,
                _ => false,
            };
            row.detail.publication != self.publication
                || !valid
                || row.common != self.ready_receipt(row.detail.pr, row.common.attempt).common
        }) {
            return Err("existing ready publication differs from the accepted vote".into());
        }
        Ok(saved)
    }

    /// Build the exact create intent or the next completed publication checkpoint.
    fn ready_receipt(&self, pr: Option<u64>, attempt: u64) -> Receipt<Ready> {
        let mut common = self.publication.vote.clone();
        common.state = if pr.is_some() { "ready" } else { "creating" }.into();
        common.attempt = attempt;
        Receipt {
            common,
            detail: Ready {
                publication: self.publication.clone(),
                pr,
            },
        }
    }

    /// Publish or reconcile a ready PR after the native runner's guarded, exact lane push.
    pub fn publish_ready(
        &self,
        cwd: &Path,
        runner: &mut impl CommandRunner,
        authority: &mut impl LandingAuthority,
    ) -> Result<Push, String> {
        let _lock = self.lock()?;
        self.confirm(authority)?;
        let prior = self.ready()?;
        let mut forge = forge::Forge::new(runner, cwd, &self.publication);
        if let Some(pr) = prior.as_ref().and_then(|row| row.detail.pr) {
            forge.pull(pr)?;
            self.confirm(authority)?;
            return Ok(Push { pr });
        }
        let pr = forge.ready(prior.is_some(), || {
            self.confirm(authority)?;
            save_exact(&self.state, &self.ready_receipt(None, 1))
        })?;
        self.confirm(authority)?;
        let attempt = if self.ready()?.is_some() { 2 } else { 1 };
        save_exact(&self.state, &self.ready_receipt(Some(pr), attempt))?;
        Ok(Push { pr })
    }

    /// Recheck classifier evidence fetched by the admitted CI provider for the saved PR.
    pub fn check_ci(
        &self,
        cwd: &Path,
        runner: &mut impl CommandRunner,
        authority: &mut impl LandingAuthority,
        pr: u64,
        ci: &CiClass,
    ) -> Result<(), String> {
        self.confirm(authority)?;
        if pr == 0 || self.ready()?.and_then(|row| row.detail.pr) != Some(pr) {
            return Err("CI request differs from the saved ready pull request".into());
        }
        forge::Forge::new(runner, cwd, &self.publication).ci(pr, ci)?;
        self.confirm(authority)
    }

    /// Save and re-read the writer's handoff without requesting train or queue admission.
    pub fn handover(
        &self,
        cwd: &Path,
        runner: &mut impl CommandRunner,
        authority: &mut impl LandingAuthority,
        pr: u64,
        ci: &CiClass,
    ) -> Result<Receipt<Landing>, String> {
        let _lock = self.lock()?;
        self.confirm(authority)?;
        if self.ready()?.and_then(|row| row.detail.pr) != Some(pr) {
            return Err("handoff request differs from the saved ready pull request".into());
        }
        let previous = read::<Handoff>(&self.state, &self.publication.vote.writer_run_id)?;
        let previous_common = previous.as_ref().map(|row| row.common.clone());
        let handoff = Handoff::bind(
            self.publication.clone(),
            pr,
            ci,
            previous.map(|row| row.detail),
        )?;
        let receipt = handoff.receipt();
        if previous_common
            .as_ref()
            .is_some_and(|common| common != &receipt.common)
        {
            return Err("stored CI checkpoint has a different handoff envelope".into());
        }
        let proof = Receipt {
            common: receipt.common.clone(),
            detail: handoff,
        };
        let existing = read::<Landing>(&self.state, &receipt.common.writer_run_id)?;
        if let Some(existing) = existing {
            if previous_common.is_none() || existing != receipt {
                return Err("stored landing handoff differs from the exact CI checkpoint".into());
            }
        } else {
            self.check_ci(cwd, runner, authority, pr, ci)?;
            save_exact(&self.state, &proof)?;
        }
        save_exact(&self.state, &receipt)?;
        Ok(receipt)
    }
}

/// Read a bounded private chain receipt.
fn read<T: Step>(state: &Path, run: &str) -> Result<Option<Receipt<T>>, String> {
    chain_record::read(state, run).map_err(|error| error.to_string())
}

/// Publish and re-read the entire typed receipt, including a replay after failed notification.
fn save_exact<T: Step>(state: &Path, receipt: &Receipt<T>) -> Result<(), String> {
    chain_record::write(state, receipt).map_err(|error| error.to_string())?;
    if read::<T>(state, &receipt.common.writer_run_id)?.as_ref() != Some(receipt) {
        return Err(format!(
            "writer checkpoint {} differs after read-back",
            T::FILE
        ));
    }
    Ok(())
}
