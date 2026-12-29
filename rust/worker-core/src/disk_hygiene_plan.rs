//! Device-scoped disk hygiene reclamation and its pressure outcomes.
use super::{display_path, HygieneReport, KeptPath};
pub use crate::shared_target::Candidate;
pub use census::count_clone_targets;
pub use discovery::{FinalProof, Layout, StatedThresholds};
use rank::{is_target, rank_slices};
pub use removal::{reclaim, reclaim_in_order, reclaim_with_final_protection, ReclaimChecks};
#[path = "disk_hygiene_census.rs"]
mod census;
#[path = "disk_hygiene_census_listing.rs"]
mod census_listing;
#[path = "disk_hygiene_plan_discovery.rs"]
mod discovery;
#[path = "disk_hygiene_rank.rs"]
mod rank;
#[path = "disk_hygiene_reclaim.rs"]
mod removal;
#[path = "disk_hygiene_scan_state.rs"]
mod scan;
use crate::cargo_pool_trim::ArtifactWalk;
use std::{
    cell::Cell,
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// One monotonic clock and limits for discovery, ranking, and reclamation.
pub struct Budget<'a> {
    pub start: Instant,
    pub(crate) first_removal: Cell<Option<Instant>>,
    pub clock: &'a dyn Fn() -> Instant,
    pub rank_for: Duration,
    pub first_for: Duration,
    pub refresh_for: Duration,
    pub pass_for: Duration,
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
            rank_for: Duration::from_secs(180),
            first_for: Duration::from_secs(240),
            refresh_for: Duration::from_secs(15),
            pass_for: Duration::from_secs(900),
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

#[derive(Default)]
pub struct Ranked {
    measured: bool,
    walk: ArtifactWalk,
    /// The ranking deadline passed before its first check: ranked last, checked at removal.
    late: bool,
    pub reason: Option<&'static str>,
    /// A build target: measured and taken before the rest.
    target: bool,
    /// The size an earlier pass measured for a directory that has not changed since.
    cached: Option<u64>,
    /// An earlier pass already came this far: taken after the others of the same size.
    wrapped: bool,
    /// A non-target left pending when the cursor passed it.
    deferred: bool,
    /// Ranking settled this row before a later removal check could change its reason.
    settled: bool,
    work: usize,
    spent: Duration,
}

impl Ranked {
    /// The size measured by this pass, else the one kept for an unchanged directory.
    pub fn estimate(&self) -> Option<u64> {
        self.measured.then_some(self.walk.bytes).or(self.cached)
    }

    /// The size this row is ordered by.
    fn size(&self) -> u64 {
        self.estimate().unwrap_or(0)
    }

    pub fn complete(&self) -> bool {
        self.walk.complete
    }
}

/// Rank provider-approved targets in round-robin slices, holding only the current target's lease.
pub fn rank_candidates(
    candidates: Vec<Candidate>,
    budget: &Budget<'_>,
) -> Vec<(Candidate, Ranked)> {
    let mut seen = BTreeSet::new();
    let mut rows: Vec<_> = candidates
        .into_iter()
        .filter(|item| seen.insert((item.path.clone(), item.identity)))
        .map(|item| {
            let target = is_target(&item);
            let row = Ranked {
                target,
                ..Ranked::default()
            };
            (item, row)
        })
        .collect();
    rank_slices(
        &mut rows,
        budget,
        budget.start + budget.rank_for,
        false,
        None,
    );
    rows
}

/// Continue incomplete measurements within the refresh budget and the overall pass deadline.
pub fn refresh_ranking(rows: &mut [(Candidate, Ranked)], budget: &Budget<'_>) {
    refresh_with_lease(rows, budget, None);
}

fn refresh_with_lease(rows: &mut [(Candidate, Ranked)], budget: &Budget<'_>, held: Option<&Path>) {
    for (_, row) in &mut *rows {
        row.work = 0;
        row.spent = Duration::ZERO;
    }
    let end = (budget.start + budget.pass_for).min((budget.clock)() + budget.refresh_for);
    rank_slices(rows, budget, end, true, held);
}
