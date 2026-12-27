//! Action and persistence interfaces of the batch step runner.
use pg_worker_core::batch_steps::{
    BatchSteps, CiClass, Claim, FastChecks, Fix, Handover, Push, Review, Worktree, Write,
};

/// An admitted review either decides the head or waits without consuming a step attempt.
pub enum ReviewAttempt {
    Decided(Review),
    Waiting(String),
}

/// One method per step type. An `Err` is a failed attempt and carries its reason.
pub trait StepActions {
    /// Restore action state only from the validated, bound checkpoint.
    fn restore(&mut self, _steps: &BatchSteps) -> Result<(), String> {
        Ok(())
    }

    /// Confirm that an unfinished action has enough durable evidence to reconcile safely.
    fn recover_attempt(&mut self, _step: &str) -> Result<bool, String> {
        Ok(false)
    }

    /// Record the disposition while the admitted supervisor lock is still held.
    fn finish(&mut self, _code: i32, _reason: Option<&str>) -> Result<(), String> {
        Ok(())
    }

    /// Persist a waiting disposition before releasing the supervisor lock.
    fn finish_waiting(&mut self, _reason: &str) -> Result<(), String> {
        Ok(())
    }

    fn claim(&mut self, items: &[String]) -> Result<Claim, String>;
    fn worktree(&mut self, claim: &str, base: &str) -> Result<Worktree, String>;
    fn write(&mut self, worktree: &str, brief: &str) -> Result<Write, String>;
    fn fast_checks(&mut self, head: &str) -> Result<FastChecks, String>;
    fn review(&mut self, head: &str, stamp: &str) -> Result<Review, String>;
    /// Bind dispatch evidence to the persisted step attempt.
    fn bind_review_attempt(&mut self, _step_index: usize, _attempt: u32) {}
    /// Run or resume review without turning deferred admission into a failure.
    fn review_attempt(&mut self, head: &str, stamp: &str) -> Result<ReviewAttempt, String> {
        self.review(head, stamp).map(ReviewAttempt::Decided)
    }
    /// Read the saved next try when a dispatched review still needs collection.
    fn review_retry_at(
        &self,
        _head: &str,
    ) -> Result<Option<chrono::DateTime<chrono::Utc>>, String> {
        Ok(None)
    }
    fn fix(&mut self, head: &str, session: &str, review: &str) -> Result<Fix, String>;
    fn push(&mut self, head: &str, stamp: &str, review: &str) -> Result<Push, String>;
    fn ci_class(&mut self, head: &str, pr: u64) -> Result<CiClass, String>;
    fn handover(&mut self, head: &str, pr: u64, run: u64, attempt: u32)
        -> Result<Handover, String>;
}

/// Receives the whole list after every recorded attempt; the last row is the new one. An
/// error means the list could not be kept, and the run stops there.
pub trait StageSink {
    /// Record intent when an action cannot safely be repeated after an interruption.
    fn before_attempt(&mut self, _step: &str, _index: usize, _attempt: u32) -> Result<(), String> {
        Ok(())
    }

    /// Settle review intent after the action durably records a wait.
    fn defer_review(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn record(&mut self, steps: &BatchSteps) -> Result<(), String>;
}
