//! The reads that only choose or count work take a snapshot of bounded age.
use crate::feeder::adapters::Transport;
use crate::feeder::{pool, Run};
use pg_worker_core::feeder::budget::may_release_without_run;
use std::path::Path;
use std::time::Instant;

const DISCOVERY_SNAPSHOT: &str = "snapshot?fmt=json&max_age=60";

/// The query of the inventory read. A reconcile releases the claim of a granted start without a
/// run record once the graph shows it no longer held, so it then needs the newest graph.
pub(in crate::feeder) fn inventory_query(state: &Path, read_only: bool) -> &'static str {
    let may_release = !read_only && may_release_without_run(state);
    if may_release {
        "snapshot?fmt=json"
    } else {
        DISCOVERY_SNAPSHOT
    }
}

/// The reviews that wait for a writer; none where the Keeper does not answer.
pub(in crate::feeder) fn ready_reviews(
    keeper: Option<&dyn Transport>,
    running: &[Run],
    end: Option<Instant>,
) -> usize {
    keeper
        .and_then(|keeper| keeper.call_before(DISCOVERY_SNAPSHOT, None, end).ok())
        .map_or(0, |snapshot| pool::ready_reviews(&snapshot, running))
}

#[cfg(test)]
mod tests;
