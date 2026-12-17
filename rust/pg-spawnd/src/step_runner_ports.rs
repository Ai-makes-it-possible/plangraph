//! Action and persistence interfaces of the batch step runner.
use pg_worker_core::batch_steps::{
    BatchSteps, CiClass, Claim, FastChecks, Fix, Push, Review, StepAttempt, TrainJoin, Worktree,
    Write,
};
use serde_json::Value;

/// One method per step type. An `Err` is a failed attempt and carries its reason.
pub trait StepActions {
    /// Restore action state only from the validated, bound checkpoint.
    fn restore(&mut self, _steps: &BatchSteps) -> Result<(), String> {
        Ok(())
    }

    /// Record the disposition while the admitted supervisor lock is still held.
    fn finish(&mut self, _code: i32) -> Result<(), String> {
        Ok(())
    }

    fn claim(&mut self, items: &[String]) -> Result<Claim, String>;
    fn worktree(&mut self, claim: &str, base: &str) -> Result<Worktree, String>;
    fn write(&mut self, worktree: &str, brief: &str) -> Result<Write, String>;
    fn fast_checks(&mut self, head: &str) -> Result<FastChecks, String>;
    fn review(&mut self, head: &str, stamp: &str) -> Result<Review, String>;
    fn fix(&mut self, head: &str, session: &str, review: &str) -> Result<Fix, String>;
    fn push(&mut self, head: &str, stamp: &str, review: &str) -> Result<Push, String>;
    /// Recover the exact push attempt before allowing any further step.
    /// The outer error parks the intent, the inner error is a completed refusal.
    fn push_attempt(
        &mut self,
        head: &str,
        stamp: &str,
        review: &str,
        _sink: &mut dyn StageSink,
    ) -> Result<Result<Push, String>, String> {
        Ok(self.push(head, stamp, review))
    }
    fn ci_class(&mut self, head: &str, pr: u64) -> Result<CiClass, String>;
    fn train_join(
        &mut self,
        head: &str,
        pr: u64,
        run: u64,
        attempt: u32,
    ) -> Result<TrainJoin, String>;
}

/// Receives the whole list after every recorded attempt; the last row is the new one. An
/// error means the list could not be kept, and the run stops there.
pub trait StageSink {
    /// Record intent when an action cannot safely be repeated after an interruption.
    fn before_attempt(&mut self, _step: &str, _index: usize, _attempt: u32) -> Result<(), String> {
        Ok(())
    }

    /// Read or update the publication evidence in the active push intent.
    fn publication(&mut self, _updated: Option<&Value>) -> Result<Option<Value>, String> {
        Err("batch push intent unavailable".into())
    }

    /// Retain a candidate row's stage identity when completing a split checkpoint.
    fn settle_row(&mut self, row: StepAttempt) -> Result<StepAttempt, String> {
        Ok(row)
    }

    fn record(&mut self, steps: &BatchSteps) -> Result<(), String>;
}
