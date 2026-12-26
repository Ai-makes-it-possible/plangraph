//! One time to merge per pull request, from the same lookup that proves its membership.
use super::fixture::Queue;

/// The stored `(pr, ready to merged seconds)` pairs, one row per pull request.
fn times(queue: &Queue) -> Vec<(u64, i64)> {
    let db = queue.db();
    let mut statement = db
        .prepare("SELECT pr, merged - ready FROM throughput_pr_time ORDER BY pr")
        .unwrap();
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

/// The reasons of the landings that still wait for an answer.
fn gaps(queue: &Queue) -> Vec<String> {
    let db = queue.db();
    let mut statement = db
        .prepare("SELECT reason FROM throughput_landing_membership_gap ORDER BY reason")
        .unwrap();
    let rows = statement.query_map([], |row| row.get(0)).unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

#[test]
fn a_draft_phase_counts_from_ready_and_a_second_tick_adds_nothing() {
    let queue = Queue::new();
    queue.collect();
    assert_eq!(times(&queue), [(12, 3600), (13, 1800)]);
    queue.collect();
    assert_eq!(times(&queue), [(12, 3600), (13, 1800)]);
    // The immutable envelope holds no new field, so a stored one never turns into a conflict.
    let report = queue.report();
    let receipt = &report["landing_membership"][0]["parts"][0]["source_receipt"];
    assert!(receipt["opened_at"].is_null() && receipt["ready_at"].is_null());
    assert_eq!(gaps(&queue), ["no_merged_pr"]);
}

#[test]
fn a_failed_lookup_is_a_gap_that_a_later_window_fills() {
    let queue = Queue::new();
    queue.disable_forge();
    queue.collect();
    assert!(times(&queue).is_empty());
    assert_eq!(gaps(&queue), ["queue_association_unavailable"; 3]);
    queue.forge(&queue.merge_head);
    // Nothing arrived in this window: only the open gaps are asked for.
    queue.collect_window("2026-11-21T20:00:00Z", "2026-11-21T21:00:00Z");
    assert_eq!(times(&queue), [(12, 3600), (13, 1800)]);
    assert_eq!(gaps(&queue), ["no_merged_pr"]);
}
