#![cfg(unix)]
#[path = "throughput_attribution/fixture.rs"]
mod fixture;

use fixture::Queue;

/// Pin both original heads, retain missing check coverage, and expose conflicting replay.
#[test]
fn queue_merges_and_squashes_retain_exact_pr_heads() {
    let queue = Queue::new();
    queue.collect();
    queue.collect();
    let report = queue.report();
    let rows = report["landing_membership"]
        .as_array()
        .expect("verified membership rows");
    assert_eq!(rows.len(), 2);
    for (row, (pr, landed, head, base, commits)) in rows.iter().zip([
        (12, &queue.merge, &queue.merge_head, &queue.base, 1),
        (13, &queue.squash, &queue.squash_head, &queue.merge, 1),
    ]) {
        assert_eq!(row["landed_sha"], *landed);
        assert_eq!(row["base_sha"], *base);
        assert_eq!(row["parts"][0]["pr"], pr);
        assert_eq!(row["parts"][0]["head"], *head);
        assert_eq!(row["parts"][0]["commits"], commits);
        assert_eq!(row["queue_check_gap"], "queue_check_unobserved");
    }
    assert_eq!(
        report["landing_membership_gaps"][0]["landed_sha"],
        queue.unmatched
    );
    assert_eq!(
        report["landing_membership_gaps"][0]["reason"],
        "no_merged_pr"
    );
    queue.forge(&queue.squash_head);
    queue.collect();
    let replay = queue.report();
    assert_eq!(replay["landing_membership"], report["landing_membership"]);
    assert!(replay["landing_membership_gaps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["landed_sha"] == queue.merge && row["reason"] == "membership_conflict"));
}
