//! The clock and stage windows of one hygiene pass.
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

/// One monotonic clock and the window of each stage, counted from that stage's own start.
pub struct Budget<'a> {
    pub start: Instant,
    pub(crate) first_removal: Cell<Option<Instant>>,
    pub clock: &'a dyn Fn() -> Instant,
    pub discover_for: Duration,
    /// All first protection checks of a pass, and the longest one of them may take.
    pub check_for: Duration,
    pub check_each_for: Duration,
    pub rank_for: Duration,
    pub first_for: Duration,
    pub refresh_for: Duration,
    /// All removals of reclamation, and again all of the sweeps after it.
    pub pass_for: Duration,
    pub diagnostics_for: Duration,
    pub candidate_for: Duration,
    pub slice_entries: usize,
    pub candidate_entries: usize,
    pub rank_entries: usize,
    pub discovery_entries: usize,
}

impl<'a> Budget<'a> {
    pub fn new(start: Instant, clock: &'a dyn Fn() -> Instant) -> Self {
        Self {
            start,
            first_removal: Cell::new(None),
            clock,
            discover_for: Duration::from_secs(45),
            check_for: Duration::from_secs(45),
            check_each_for: Duration::from_secs(10),
            rank_for: Duration::from_secs(45),
            first_for: Duration::from_secs(60),
            refresh_for: Duration::from_secs(15),
            pass_for: Duration::from_secs(300),
            diagnostics_for: Duration::from_secs(30),
            candidate_for: Duration::from_secs(2),
            slice_entries: 1024,
            candidate_entries: 250_000,
            rank_entries: 1_000_000,
            discovery_entries: 16_384,
        }
    }
    /// Record the first mutation boundary while the current stage still has time.
    pub fn before_unlink(&self, end: Instant) -> bool {
        let now = (self.clock)();
        if now < end {
            self.first_removal
                .set(self.first_removal.get().or(Some(now)));
        }
        now < end
    }
}
