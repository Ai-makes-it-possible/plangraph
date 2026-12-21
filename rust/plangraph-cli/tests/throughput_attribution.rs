#![cfg(unix)]
#[path = "throughput_attribution/fixture.rs"]
mod fixture;

use fixture::Queue;
use serde_json::json;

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

/// Count first merges and current-epoch verified releases independently from Keeper closure.
#[test]
fn queue_landing_counts_one_batch_and_keeps_live_and_close_distinct() {
    let queue = Queue::new();
    let deploy = |sha: &str, epoch, verified| {
        json!({
            "kind":"deploy","epoch":epoch,"verified":verified,"at":"2026-11-21T11:40:00Z",
            "ref":{"source":"host-sync","hosts":{"fixture-worker":sha},"landings":[sha]},
        })
    };
    queue.snapshot(json!([
        {"project":"fixture","key":"fixture:MERGE","state":"open","epoch":0,
            "evidence":[deploy(&queue.merge,0,true)]},
        {"project":"fixture","key":"fixture:SQUASH","state":"done","epoch":2,
            "done_at":"2026-11-21T11:45:00Z",
            "evidence":[deploy(&queue.squash,1,true),deploy(&queue.squash,2,false)]},
        {"project":"fixture","key":"fixture:UNMATCHED","state":"open","epoch":1,
            "evidence":[deploy(&queue.unmatched,1,true)]}
    ]));
    queue.collect();
    queue.collect();
    let report = queue.report();
    assert_eq!(report["hours"][0]["batches_merged"], 2);
    for row in [&report["hours"][0], &report["days"][0]] {
        assert_eq!(row["batches_merged"], 2);
        assert_eq!(row["items_merged"], 2);
        assert_eq!(row["items_live"], 1);
        assert_eq!(row["items_closed"], 1);
    }
    assert_eq!(report["live_completions"][0]["item"], "fixture:MERGE");
    assert_eq!(
        report["live_completion_gaps"],
        json!([{
            "item":"fixture:SQUASH",
            "landed_sha":queue.squash,
            "reason":"live_receipt_unobserved",
        }])
    );
}
