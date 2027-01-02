//! Native CLI writer lifecycle, independent of placement and transport.
use crate::writer_control::STOPPED;
use serde_json::Value;
#[cfg(unix)]
use std::path::PathBuf;
#[path = "native_writer_blocked.rs"]
pub(crate) mod blocked;
#[path = "native_writer_flow.rs"]
mod flow;
#[path = "native_writer_nav.rs"]
pub(crate) mod nav;
#[path = "native_writer_prompt.rs"]
mod prompt_text;
#[path = "native_writer_push.rs"]
mod push;
#[path = "native_writer_quota.rs"]
pub(crate) mod quota;
#[path = "native_writer_review_record.rs"]
mod review_record;
#[path = "native_writer_round.rs"]
pub(crate) mod rounds;
pub(crate) use review_record::{record_head_acceptance, record_review};
#[path = "native_writer_stage.rs"]
pub(crate) mod stage;
#[path = "native_writer_timing.rs"]
mod timing;
use timing::resume_review_fix;
pub(crate) use timing::writer_slice_keys;
pub(super) use timing::{begin_fix_round, complete_fix_round, verify_round_head};
#[cfg(target_os = "linux")]
pub(crate) use timing::{execute_turn as batch_turn, fix_prompt};
/// Drive the whole batch through review, affected checks and publication in one session.
pub(crate) trait Driver {
    fn prepare(&mut self) -> Result<String, String>;
    /// Provision writer hooks once the base admission is saved.
    fn prepare_hooks(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn refresh_base(&mut self) -> Result<String, String>;
    fn prepare_review(&mut self, _head: &str) -> Result<Option<ReviewBase>, String> {
        Ok(None)
    }
    /// Sample the filesystem that limits this writer's available space.
    fn disk_free(&mut self) -> Result<DiskSample, String>;
    /// Build or load the navigation index for `commit` before a writer turn: the record entry
    /// naming its identity and commit, or None when the host has no index builder.
    fn prepare_context(&mut self, _commit: &str) -> Result<Option<Value>, String> {
        Ok(None)
    }
    /// Finish build admission before opening the writer turn interval.
    fn prepare_turn(&mut self, _record: &mut Value) -> Result<(), String> {
        Ok(())
    }
    fn execute(&mut self, session: Option<&str>, prompt: &str) -> Result<String, String>;
    /// Read the commit hook's refusal from the turn just completed.
    fn commit_refusal(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Read the commit hook's Python policy refusal for the turn just completed.
    fn language_refusal(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn head(&mut self) -> Result<String, String>;
    /// Report staged or unstaged tracked changes in the writer worktree.
    fn tracked_changes(&mut self) -> Result<bool, String> {
        Ok(false)
    }
    /// Verify clean tracked and untracked source state for a no-diff reply.
    fn clean_source(&mut self) -> Result<bool, String> {
        Err("writer does not support source verification".into())
    }
    /// Locate the private review artifact root for this writer run.
    fn blocked_artifact_root<'a>(&'a self, record: &'a Value) -> Option<&'a std::path::Path> {
        record["review_dir"].as_str().map(std::path::Path::new)
    }
    fn has_commits_beyond(&mut self, base: &str, head: &str) -> Result<bool, String>;
    /// Run the fast checks on `head`; success writes that head's stamp.
    fn fast_checks(&mut self, head: &str) -> Result<(), String>;
    /// Count the failed check steps for this head.
    fn failed_check_count(&self, _head: &str) -> u64 {
        1
    }
    /// Return the host state that owns this writer's round ledger.
    fn round_state(&self) -> Option<&std::path::Path> {
        None
    }
    /// The routing ledger that observes a successful provider turn on this host.
    #[cfg(unix)]
    fn leg_state_path(&self) -> Result<Option<PathBuf>, String> {
        self.round_state()
            .map(|_| crate::leg_state::path())
            .transpose()
    }
    /// Release the build target and reclaim it after a terminal run.
    fn end_cargo_target(&mut self, _completed: bool) {}
    /// Collect the admission record for this run, including wait duration and holder identity.
    fn cargo_check_waits(&self) -> Option<Value> {
        None
    }
    /// Choose a host for a new head, when the driver supports fleet placement.
    fn place_fast_checks(&mut self, _record: &Value) -> Option<Value> {
        None
    }
    /// Run on the host previously selected for this head.
    fn fast_checks_at(&mut self, head: &str, _placement: &Value) -> Result<(), String> {
        self.fast_checks(head)
    }
    /// Whether the fast-checks stamp for exactly `head` exists.
    fn stamped(&mut self, head: &str) -> bool;
    /// Store the order evidence of `head` where the pre-push hook reads it, before the push.
    fn store_order(&mut self, _record: &Value, _head: &str) -> Result<(), String> {
        Ok(())
    }
    /// Whether a check program was launched over `head` and ended; a driver that runs its
    /// checks itself has launched them.
    fn check_ended(&mut self, _head: &str) -> bool {
        true
    }
    /// Whether the check program of an attempt that began at `since_ms` (epoch milliseconds) or
    /// later was launched and ended. A marker that names no attempt is unknown: not counted.
    fn check_ended_since(&mut self, _head: &str, _since_ms: i64) -> bool {
        true
    }
    /// Start one review run on `head` and return its structured verdict, read from the
    /// review run record: `verdict` (ACCEPT, REQUEST_CHANGES or no_verdict), `head`,
    /// `run_id`, `text`. `previous` is the last REQUEST_CHANGES review, for a delta review.
    fn review(&mut self, head: &str, previous: Option<&Value>) -> Result<Value, String>;
    /// Decide whether the accepted review may also cover a check-fix commit.
    fn small_check_fix(&self, _accepted: &str, _fixed: &str) -> bool {
        false
    }
    /// Run the repository's short gates before opening a review.
    fn pre_review_gates(&mut self) -> Result<(), String> {
        self.gates()
    }
    /// Publication gates, including profile-specific held-out evidence.
    fn gates(&mut self) -> Result<(), String>;
    /// Push the accepted head; returns the pushed ref, or None when no push is configured.
    fn push(&mut self, _head: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Book a usage-limit stop of the writer leg in the leg state the route reads.
    fn record_quota(&mut self, _limit: &quota::Limit) -> Result<(), String> {
        Ok(())
    }
    /// Back off before fast-check rerun `attempt` (1-based) after an infrastructure refusal.
    fn infra_wait(&mut self, attempt: u32) {
        std::thread::sleep(std::time::Duration::from_secs(
            30 << attempt.saturating_sub(1).min(3),
        ));
    }
    fn define_writer_slices(&self, _record: &Value, _head: &str) -> Result<Option<Value>, String> {
        Ok(None)
    }
    fn save(&mut self, record: &Value) -> Result<(), String>;
    fn pending_steer(&self, _record: &Value) -> Result<Vec<crate::native_steer::Message>, String> {
        Ok(Vec::new())
    }
    /// Skill text from origin/main of the run checkout; absent when unreadable.
    fn skill(&mut self, _name: &str) -> Result<String, String> {
        Err("skill unavailable".into())
    }
}
#[derive(serde::Serialize)]
pub(crate) struct ReviewBase {
    pub head: String,
    pub base: String,
    pub upstream_floor: String,
    pub diff_base: String,
    pub main: String,
    pub observed_main: String,
    pub mode: &'static str,
    /// The unmerged paths of a `conflict` basis.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub conflict_files: Vec<String>,
    #[serde(skip)]
    pub already_on_main: bool,
}
/// Review attempts per round before the run ends BLOCKED for want of a verdict.
pub(crate) const REVIEW_TRIES: usize = 3;
/// Free disk a writer start needs, before and after its worktree is created.
pub(crate) const DISK_FLOOR_GB: u64 = 5;
const REVIEW_DEFERRED: &str = "deferred_to_batch_seat";
const REVIEW_SETUP_GAP: &str = "review_setup_gap";
/// Fast-check fix turns per head before the run fails.
const FAST_CHECK_FIXES: usize = 2;
/// A refused push can trigger two fix turns, subject to the overall review cap.
const PUSH_FIXES: usize = 2;
/// Resumes after turns that left no commit beyond the base before the run fails.
const NO_COMMIT_RESUMES: usize = 2;
/// Fast-check reruns on the same head after infrastructure refusals before the run ends
/// BLOCKED `gate_unavailable` (resumable; never `no_commit`).
const INFRA_RERUNS: u32 = 4;
pub(crate) const FAST_CHECKS_BUSY: &str = "fast_checks_busy";
const FAST_CHECK_BUSY_TRIES: u32 = 3;
/// Refusals of the build infrastructure, not of the change: a cargo pool slot or the cargo
/// lease stayed busy, or the disk is below its floor.
const INFRA_MARKERS: &[&str] = &[
    "cargo pool slots are busy",
    "cargo lease unavailable",
    "CargoLeaseTimeout",
    "cache lease held",
    "disk_low",
];
/// Failures of the change itself; a fast-check output carrying one goes to the writer.
const CHANGE_MARKERS: &[&str] = &[
    "error[",
    "FAILED",
    "panicked at",
    "could not compile",
    "Diff in ",
];
/// The infrastructure cause of a fast-check failure whose only errors are infrastructure refusals.
pub(crate) fn infra_cause(failure: &str) -> Option<&'static str> {
    if CHANGE_MARKERS.iter().any(|m| failure.contains(m)) {
        return None;
    }
    INFRA_MARKERS.iter().copied().find(|m| failure.contains(m))
}
/// Whether a failed check still ran over the change: no stop, busy pool or refusal of the build
/// infrastructure.
pub(crate) fn check_ran(failure: &str) -> bool {
    failure != STOPPED
        && !failure.starts_with(FAST_CHECKS_BUSY)
        && !failure.starts_with("gate timed out:")
        && infra_cause(failure).is_none()
}
/// The exit of a turn or gate whose Cargo lease wait used up its bound. Nothing retries it.
pub(super) const LEASE_SPENT: i32 = 12;
/// `code`, or `LEASE_SPENT` for a failure that carries a spent lease wait.
pub(super) fn exit_of(code: i32, failure: &str) -> i32 {
    if pg_worker_core::cargo_lease_wait::is_spent(failure) {
        LEASE_SPENT
    } else {
        code
    }
}
#[path = "native_writer_checks.rs"]
mod checks;
use checks::{
    fast_checks_through_infra, final_gates, push_failure, resume, review_round, round_cap,
};
pub(crate) use checks::{high_med, round_stop};
#[path = "native_writer_lifecycle.rs"]
mod lifecycle;
pub(super) use lifecycle::admit_disk;
#[cfg(test)]
use lifecycle::finish;
pub(crate) use lifecycle::{
    clear_ended, run, run_recheck, run_resume, DiskSample, RESUME_REOPEN_FIELDS,
    SAVED_REOPEN_FIELDS,
};

#[cfg(test)]
#[path = "native_writer_infra_tests.rs"]
mod infra_tests;
#[cfg(test)]
#[path = "native_writer_lane_tests.rs"]
mod lane_tests;
#[cfg(test)]
#[path = "native_writer_tests.rs"]
mod tests;
