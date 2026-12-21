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
    for (row, (pr, landed, head, base, mode)) in rows.iter().zip([
        (12, &queue.merge, &queue.merge_head, &queue.base, "merge"),
        (
            13,
            &queue.squash,
            &queue.squash_head,
            &queue.merge,
            "single_commit",
        ),
    ]) {
        assert_eq!(row["landed_sha"], *landed);
        assert_eq!(row["base_sha"], *base);
        assert_eq!(row["parts"][0]["pr"], pr);
        assert_eq!(row["parts"][0]["head"], *head);
        assert_eq!(row["mode"], mode);
        assert_eq!(row["parts"][0]["commits"], 1);
        assert_eq!(row["membership_status"], "membership_unknown");
        assert_eq!(row["parts"][0]["review_status"], "unknown");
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
    let mut unverified_number = deploy(&queue.squash, 2, true);
    unverified_number["verified"] = json!(1);
    queue.snapshot(json!([
        {"project":"fixture","key":"fixture:MERGE","state":"open","epoch":0,
            "evidence":[deploy(&queue.merge,0,true)]},
        {"project":"fixture","key":"fixture:SQUASH","state":"done","epoch":2,
            "done_at":"2026-11-21T11:45:00Z",
            "evidence":[deploy(&queue.squash,1,true),deploy(&queue.squash,2,false),unverified_number]},
        {"project":"fixture","key":"fixture:UNMATCHED","state":"open","epoch":1,
            "evidence":[deploy(&queue.unmatched,1,true)]}
    ]));
    queue.collect();
    queue.collect();
    let report = queue.report();
    assert_eq!(report["hours"][0]["batches_merged"], 2);
    for row in [&report["hours"][0], &report["days"][0]] {
        assert_eq!(row["batches_merged"], 2);
        assert_eq!(row["verified_batches_merged"], 2);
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

/// Forge publication after a cutoff becomes visible in the next observed hour.
#[test]
fn queue_landing_uses_forge_time_across_hour_boundary() {
    let queue = Queue::new();
    queue.forge_at(&queue.merge_head, "2026-11-21T12:00:00Z", 1);
    queue.collect();
    let first = queue.report();
    assert_eq!(first["hours"][0]["verified_batches_merged"], 1);
    assert!(!first["landing_membership"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["landed_sha"] == queue.merge));
    queue.disable_forge();
    queue.collect_window("2026-11-21T12:00:00Z", "2026-11-21T13:00:00Z");
    let next = queue.report();
    assert_eq!(next["hours"][0]["verified_batches_merged"], 1);
    assert_eq!(next["hours"][1]["verified_batches_merged"], 1);
    assert!(next["landing_membership"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["landed_sha"] == queue.merge && row["merged_at"] == "2026-11-21T12:00:00Z"));
    assert!(next["landing_membership_gaps"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["reason"] != "queue_merge_time_outside_window"));
}

/// A proved PR with unknown item attribution cannot yield complete item totals.
#[test]
fn queue_landing_with_unknown_items_reports_incomplete_counts() {
    let queue = Queue::new();
    queue.forge(&queue.squash_head);
    queue.collect();
    let report = queue.report();
    for row in [&report["hours"][0], &report["days"][0]] {
        assert_eq!(row["verified_batches_merged"], 2);
        assert!(row["items_merged"].is_null(), "{row}");
        assert!(row["items_live"].is_null(), "{row}");
    }
    assert!(
        report["live_completion_gaps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["landed_sha"] == queue.merge
                && row["reason"] == "landing_items_unobserved")
    );
}

/// A linear last commit does not prove the introduced range for a multipart PR.
#[test]
fn linear_landing_does_not_guess_rebased_part_attribution() {
    let queue = Queue::new();
    queue.forge_at(&queue.merge_head, "2026-11-21T11:10:00Z", 2);
    queue.collect();
    let report = queue.report();
    let linear = &report["landing_membership"][1];
    assert_eq!(linear["mode"], "topology_unknown");
    assert!(linear["parts"][0]["items"].is_null());
    assert!(linear["parts"][0]["commits"].is_null());
}

/// Report rejects damaged envelopes as data errors before attempting attribution.
#[test]
fn report_refuses_non_object_landing_membership() {
    let queue = Queue::new();
    queue.collect();
    queue
        .db()
        .execute("UPDATE throughput_landing_membership SET envelope='[]'", [])
        .unwrap();
    let output = queue
        .cli()
        .args(["report", fixture::REPO])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid stored landing membership"));
}

/// A digest from an older JSON object ordering does not conflict with equivalent evidence.
#[test]
fn membership_replay_preserves_equivalent_legacy_serialization() {
    let queue = Queue::new();
    queue.collect();
    let connection = queue.db();
    let stored: String = connection
        .query_row(
            "SELECT envelope FROM throughput_landing_membership WHERE landed_sha=?1",
            [&queue.merge],
            |row| row.get(0),
        )
        .unwrap();
    let original: serde_json::Value = serde_json::from_str(&stored).unwrap();
    let reordered = original
        .as_object()
        .unwrap()
        .iter()
        .rev()
        .map(|(field, value)| format!("{}:{value}", json!(field)))
        .collect::<Vec<_>>()
        .join(",");
    connection.execute(
        "UPDATE throughput_landing_membership SET envelope=?1,digest='previous-order' WHERE landed_sha=?2",
        [format!("{{{reordered}}}"), queue.merge.clone()]).unwrap();
    queue.collect();
    let report = queue.report();
    assert_eq!(report["landing_membership"][0]["digest"], "previous-order");
    assert!(!report["landing_membership_gaps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["landed_sha"] == queue.merge && row["reason"] == "membership_conflict"));
}

/// Proved queue PRs do not add a second batch for the same legacy landing.
#[test]
fn queue_batches_keep_legacy_summary_separate() {
    let queue = Queue::new();
    queue
        .db()
        .execute(
            "INSERT INTO landing VALUES(?1,?2,'legacy','[12]',NULL,'2026-11-21T11:10:00Z')",
            [fixture::REPO, &queue.merge],
        )
        .unwrap();
    queue.collect();
    let report = queue.report();
    assert_eq!(report["hours"][0]["batches_merged"], 2);
    assert_eq!(report["hours"][0]["verified_batches_merged"], 2);
    assert_eq!(
        report["trains"][0]["membership_status"],
        "membership_unknown"
    );
}
