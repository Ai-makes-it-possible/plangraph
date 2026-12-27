#![cfg(unix)]
#[path = "throughput_attribution/fixture.rs"]
mod fixture;
#[path = "throughput_attribution/merge_time.rs"]
mod merge_time;
#[path = "throughput_attribution/sources.rs"]
mod sources;

use fixture::Queue;
use serde_json::json;
use sha2::{Digest, Sha256};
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
    queue.forge_only_merge_at("2026-11-21T12:00:00Z");
    queue.collect_window("2026-11-21T11:00:00Z", "2026-11-21T11:15:00Z");
    let first = queue.report();
    assert_eq!(first["hours"][0]["commits"], 2);
    assert_eq!(first["hours"][0]["verified_batches_merged"], 0);
    assert_eq!(first["landing_membership"], json!([]));
    queue.disable_forge();
    queue.collect_window("2026-11-21T12:00:00Z", "2026-11-21T13:00:00Z");
    let next = queue.report();
    assert_eq!(next["hours"][0]["verified_batches_merged"], 0);
    assert_eq!(next["hours"][1]["hour"], "2026-11-21T12:00:00Z");
    assert_eq!(next["hours"][1]["commits"], 0);
    assert_eq!(next["hours"][1]["verified_batches_merged"], 1);
    assert_eq!(next["landing_membership"][0]["landed_sha"], queue.merge);
    assert_eq!(
        next["landing_membership"][0]["merged_at"],
        "2026-11-21T12:00:00Z"
    );
    assert_eq!(next["landing_membership_gaps"], json!([]));
}

/// A failed lookback outside an observed hour contributes no coverage gap.
#[test]
fn queue_report_limits_lookup_gaps_to_captured_hours() {
    let queue = Queue::new();
    queue.disable_forge();
    queue.collect_window("2026-11-21T12:00:00Z", "2026-11-21T13:00:00Z");
    assert_eq!(queue.report()["landing_membership_gaps"], json!([]));

    queue.collect_window("2026-11-21T11:00:00Z", "2026-11-21T11:15:00Z");
    let report = queue.report();
    let gaps = report["landing_membership_gaps"].as_array().unwrap();
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert_eq!(gaps[0]["landed_sha"], queue.merge);
    assert_eq!(gaps[0]["reason"], "queue_association_unavailable");
}

/// A conflict pinned to an observed forge merge stays visible outside Git-time coverage.
#[test]
fn queue_report_keeps_conflicts_for_covered_membership() {
    let queue = Queue::new();
    queue.forge_at(&queue.merge_head, "2026-11-21T12:00:00Z", 1);
    queue.collect_window("2026-11-21T12:00:00Z", "2026-11-21T13:00:00Z");
    queue.forge_at(&queue.squash_head, "2026-11-21T12:00:00Z", 1);
    queue.collect_window("2026-11-21T12:00:00Z", "2026-11-21T13:00:00Z");
    let report = queue.report();
    let gap = &report["landing_membership_gaps"][0];
    assert_eq!(gap["landed_sha"], queue.merge);
    assert_eq!(
        gap["observed_at"],
        report["landing_membership"][0]["landed_at"]
    );
    assert_eq!(gap["reason"], "membership_conflict");
    assert_eq!(report["hours"][0]["verified_batches_merged"], 0);
}

/// The reported digest hashes the exact envelope stored before read-time projection.
#[test]
fn queue_report_digest_identifies_the_stored_envelope() {
    let queue = Queue::new();
    queue.collect();
    let stored: String = queue
        .db()
        .query_row(
            "SELECT envelope FROM throughput_landing_membership WHERE landed_sha=?1",
            [&queue.merge],
            |row| row.get(0),
        )
        .unwrap();
    let report = queue.report();
    let mut shown = report["landing_membership"][0].clone();
    assert_eq!(
        shown["stored_envelope_digest"],
        format!("{:x}", Sha256::digest(stored.as_bytes()))
    );
    shown
        .as_object_mut()
        .unwrap()
        .remove("stored_envelope_digest");
    assert_ne!(
        shown,
        serde_json::from_str::<serde_json::Value>(&stored).unwrap()
    );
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

/// An older JSON order and the absence of a branch do not contradict a new forge receipt.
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
    let mut original: serde_json::Value = serde_json::from_str(&stored).unwrap();
    let branch = original["parts"][0]["source_receipt"]
        .as_object_mut()
        .unwrap()
        .remove("head_branch");
    assert_eq!(branch, Some(json!("codex/batch-12")));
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
    assert_eq!(
        report["landing_membership"][0]["stored_envelope_digest"],
        "previous-order"
    );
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
            ["Fixture/Repo", &queue.merge],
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
#[path = "throughput_attribution/repository_move.rs"]
mod repository_move;
/// The production collector consolidates legacy keys before rebuilding historical totals.
#[test]
fn collector_migrates_case_variant_history() {
    let queue = Queue::new();
    let db = queue.db();
    db.execute_batch(
        "CREATE TABLE throughput_hourly(repo TEXT,bucket INTEGER,through INTEGER,commits INTEGER,items_closed INTEGER,PRIMARY KEY(repo,bucket));
         INSERT INTO throughput_hourly VALUES ('Fixture/Repo',0,3600,4,3),('fixture/repo',0,1800,2,1),
             ('fixture/repo',3600,7200,5,1);
         CREATE TABLE throughput_daily(repo TEXT,day TEXT,observed_seconds INTEGER,commits INTEGER,items_closed INTEGER,PRIMARY KEY(repo,day));
         INSERT INTO throughput_daily VALUES ('Fixture/Repo','1970-01-01',100,100,100),
             ('fixture/repo','1970-01-01',200,200,200);
         CREATE TABLE throughput_writer_hourly(repo TEXT,bucket INTEGER,through INTEGER,host TEXT,running INTEGER,measured INTEGER,active INTEGER,PRIMARY KEY(repo,bucket,host));
         INSERT INTO throughput_writer_hourly VALUES ('Fixture/Repo',0,3600,'fixture',2,2,2),
             ('fixture/repo',0,1800,'fixture',1,1,1);
         CREATE TABLE throughput_quota_window(repo TEXT,bucket INTEGER,through INTEGER,provider TEXT,account TEXT,window TEXT,reset INTEGER,remaining REAL,PRIMARY KEY(repo,bucket,provider,account,window));
         INSERT INTO throughput_quota_window VALUES ('Fixture/Repo',0,3600,'fixture','account','weekly',NULL,80),
             ('fixture/repo',0,1800,'fixture','account','weekly',NULL,40);",
    ).unwrap();
    queue.collect();
    let day = db.query_row(
        "SELECT count(*),sum(observed_seconds),sum(commits),sum(items_closed) FROM throughput_daily WHERE day='1970-01-01'",
        [],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?, row.get::<_, i64>(3)?)),
    ).unwrap();
    assert_eq!(day, (1, 7200, 9, 4));
    for table in [
        "throughput_hourly",
        "throughput_writer_hourly",
        "throughput_quota_window",
    ] {
        let hour: (i64, i64, String) = db
            .query_row(
                &format!("SELECT count(*),max(through),min(repo) FROM {table} WHERE bucket=0"),
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(hour, (1, 3600, "Fixture/Repo".into()), "{table}");
    }
}

/// Repeated failed moves roll back the store and release their staged backups.
#[test]
fn collector_discards_failed_move_backups() {
    let queue = Queue::new();
    queue.collect();
    let db = queue.db();
    db.execute(
        "UPDATE throughput_landing_membership SET envelope='invalid'",
        [],
    )
    .unwrap();
    let forge = queue.path("forge.json");
    let current = "new/repo";
    let former = fixture::REPO;
    std::fs::write(
        &forge,
        std::fs::read_to_string(&forge)
            .unwrap()
            .replace(former, current),
    )
    .unwrap();
    for _ in 0..2 {
        let result = queue
            .cli()
            .env("PLANGRAPH_THROUGHPUT_FORMER_REPO", former)
            .args(["tick", current, fixture::PROJECT, "main", "keeper.json"])
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("invalid landing membership envelope"),
            "{result:?}"
        );
    }
    assert!(std::fs::read_dir(queue.path(".")).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("landing-before-repository-move-")
    }));
    let repo = db
        .query_row("SELECT repo FROM throughput_hourly LIMIT 1", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap();
    assert_eq!(repo, former);
}
