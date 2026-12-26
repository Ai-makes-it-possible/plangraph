//! The rollout steps around ready-built programs: the canary keeps them, a receiving host takes them.
use super::super::ready_set::{self, Set, Wanted};
use super::super::ready_set_keep;
use super::Cycle;
use pg_worker_core::redact;

impl Cycle<'_> {
    /// What this host asks of its canary for the revision of this cycle.
    fn wanted(&self) -> Wanted<'_> {
        Wanted {
            repo: &self.config.repo,
            home: self.home,
            host: &self.config.host,
            canary: &self.config.canary,
            sha: &self.sha,
            keeper: self.config.with_keeper_backup,
        }
    }

    /// Wait for a canary that has not installed the revision yet, up to the time of a rollout.
    pub(super) fn await_canary_set(&mut self) -> Result<Option<String>, String> {
        self.step = ready_set::STEP;
        self.wanted()
            .wait("the canary has not published its receipt")
            .map(|()| None)
            .map_err(|error| error.to_string())
    }

    /// Fetch the canary's verified set, or `None` while it is still expected.
    pub(super) fn receive_set(&mut self) -> Result<Option<Set>, String> {
        let step = self.step;
        self.step = ready_set::STEP;
        let set = self.wanted().receive().map_err(|error| error.to_string())?;
        self.step = step;
        Ok(set)
    }

    /// On the canary, keep the installed programs for hosts that do not compile. A failure is
    /// a finding of its own, open until a set is kept, and leaves this host's release in place.
    pub(super) fn keep_ready_set(&self) {
        const STEP: &str = "keep-release-set";
        const MARKER: &str = "keep-release-set-failed";
        let config = self.config;
        if self.dry_run || config.host != config.canary {
            return;
        }
        let kept = ready_set_keep::keep(
            &config.repo,
            self.home,
            &self.sha,
            config.with_keeper_backup,
        );
        let Err(error) = kept else {
            ready_set::close(self.home, &config.host, STEP, MARKER, &self.sha);
            return;
        };
        let error = redact::redact(&error.to_string());
        eprintln!(
            "FAIL host-sync {} {} {STEP}: {error}",
            config.host, self.sha
        );
        ready_set::report_failure(self.home, &config.host, STEP, MARKER, &self.sha, &error);
    }
}
