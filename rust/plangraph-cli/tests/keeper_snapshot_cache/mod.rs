//! Acceptance tests for the committed snapshot cache through the installed daemon.
mod consumers;
mod fixture;
mod hooks;
use super::test_python;
pub(super) use hooks::install_packages;

use fixture::{run, Fixture};
use pyo3::prelude::*;

pub(super) const TESTS: &[crate::harness::Trial] = crate::harness::trials!["keeper_snapshot_cache::";
    deployment::keeper_snapshot_cache_follows_updates_with_equal_id_sums,
    deployment::keeper_snapshot_cache_reports_a_lost_deployment_read,
    deployment::keeper_snapshot_cache_retries_a_file_write_after_a_lost_reader,
    deployment::keeper_snapshot_cache_orders_writers_by_their_ticket,
    deployment::keeper_snapshot_cache_serves_the_old_schema,
    deployment::keeper_snapshot_cache_follows_deployment_rows,
    keeper_snapshot_cache_keeps_idle_consumers_coherent,
    compression::keeper_snapshot_cache_negotiates_gzip,
    protocol::keeper_snapshot_cache_serves_s1_projections,
    protocol::keeper_snapshot_cache_checks_permissions_on_hits,
    protocol::keeper_snapshot_cache_reports_per_call_cost,
    lifecycle::keeper_snapshot_cache_coalesces_one_head,
    lifecycle::keeper_snapshot_cache_advances_on_committed_head,
    lifecycle::keeper_snapshot_cache_retries_failed_generations,
    lifecycle::keeper_snapshot_cache_keeps_file_lifecycle,
    reads::keeper_read_queries_on_a_finished_head,
    reads::keeper_read_answers_match_the_old_path,
    reads::keeper_direct_read_deployment_projections,
    reads::keeper_read_phase_fixture,
    read_revision::keeper_sessions_disable_jit,
    read_revision::keeper_reads_bypass_legacy_revision_scans,
    read_revision::keeper_read_probe_recovers_from_lock_timeout,
    read_revision::keeper_train_revision_follows_open_projection,
];

/// Register exact selectors through the shared database-aware daemon runner.
macro_rules! case {
    ($(#[$description:meta])* $name:ident, |$fixture:ident| $body:block) => {
        $(#[$description])*
        pub(crate) fn $name() {
            run(
                concat!(module_path!(), "::", stringify!($name)),
                |$fixture| $body,
            );
        }
    };
}

mod compression;
mod deployment;
mod lifecycle;
mod protocol;
mod read_profile;
mod read_revision;
mod read_trace;
mod reads;

case!(
    /// Rehearse idle consumers and their next committed generation.
    keeper_snapshot_cache_keeps_idle_consumers_coherent,
    |f| {
        consumers::exercise(f);
    }
);

/// Make a real event on the writer without coupling the test's publication schedule.
fn priority(f: &Fixture, n: u8) {
    f.mutate(|store, router| {
        store
            .call_method1("set_priority", (router, "demo:TASK", n))
            .map(drop)
    });
}
