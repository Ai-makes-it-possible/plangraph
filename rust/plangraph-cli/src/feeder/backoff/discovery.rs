//! The reads that only choose or count work take a snapshot of bounded age.
use super::{saved, Dispatch};
use crate::feeder::adapters::Transport;
use crate::feeder::{pool, Run};
use std::path::Path;
use std::time::Instant;

const DISCOVERY_SNAPSHOT: &str = "snapshot?fmt=json&max_age=60";

/// The query of the inventory read. A reconcile releases the claim of a granted start without a
/// run record once the graph shows it no longer held, so it then needs the newest graph.
pub(in crate::feeder) fn inventory_query(state: &Path, read_only: bool) -> &'static str {
    let may_release = !read_only
        && saved(state)
            .iter()
            .any(|record| record.outcome.is_none() && record.dispatch == Dispatch::Granted);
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
