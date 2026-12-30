use super::*;
use pg_worker_core::resource_history::harness::{self, Coverage, Inbox, Page, Session, Tokens};

/// The normal collector records the private page and counts its malformed lines.
#[test]
fn collection_stores_private_harness_sessions_and_coverage() {
    let queue = Queue::new();
    let last = chrono::DateTime::parse_from_rfc3339(WINDOW[0])
        .unwrap()
        .timestamp();
    let id = harness::session_tag("fixture writer");
    let page = Page {
        records: vec![Session {
            id: id.clone(),
            repository: harness::repository_tag("github.com", REPO),
            last: Some(last),
            ended: Some(last),
            role: Some("implement".into()),
            skipped_lines: 1,
            tokens: Some(Tokens {
                total: 8,
                ..Tokens::default()
            }),
            ..Session::default()
        }],
        coverage: Coverage {
            skipped_lines: 1,
            ..Coverage::default()
        },
    };
    Inbox::record(
        &queue.path(harness::INBOX),
        &[json!({
            "host":"fixture-node","readable":true,(harness::SOURCE):page
        })],
        last,
    )
    .unwrap();
    let output = collect(&queue, WINDOW, &[]);
    assert_eq!(output["sources"][harness::SOURCE]["state"], "stale");
    let db = queue.db();
    let stored: String = db
        .query_row(
            "SELECT session_id FROM throughput_harness_session WHERE repo=?1",
            [REPO],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, id);
    assert_eq!(
        sum(&queue, "SELECT skipped FROM throughput_harness_coverage"),
        1
    );
    assert!(!output.to_string().contains(&id));
}

/// A late native record replaces the harness projection even after its inbox is removed.
#[test]
fn collection_reconciles_session_measurements_in_both_arrival_orders() {
    for native_first in [false, true] {
        let queue = Queue::new();
        let start = chrono::DateTime::parse_from_rfc3339(WINDOW[0])
            .unwrap()
            .timestamp();
        let page = Page {
            records: vec![Session {
                id: harness::session_tag("fixture writer"),
                repository: harness::repository_tag("github.com", REPO),
                started: Some(start + 5),
                last: Some(start + 55),
                ended: Some(start + 55),
                role: Some("implement".into()),
                model: Some("fixture-model".into()),
                tokens: Some(Tokens {
                    total: 8,
                    ..Tokens::default()
                }),
                ..Session::default()
            }],
            coverage: Coverage {
                complete: true,
                ..Coverage::default()
            },
        };
        let path = queue.path(harness::INBOX);
        let host = json!({"host":"fixture-node","readable":true,(harness::SOURCE):page});
        let runs = [("PLANGRAPH_THROUGHPUT_RUNS", "runs")];
        fs::create_dir_all(queue.path("runs/native")).unwrap();
        let native =
            || {
                fs::write(queue.path("runs/native/record.json"), json!({
                "run_id":"fixture-run","run_kind":"native-codex","session_id":"fixture writer",
                "started":start+10,"ended":start+30,"host":"native-node"
            }).to_string()).unwrap();
            };
        if native_first {
            native();
        }
        Inbox::record(&path, &[host], chrono::Utc::now().timestamp()).unwrap();
        collect(&queue, WINDOW, &runs);
        assert_eq!(
            sum(
                &queue,
                "SELECT sum(CAST(tokens AS INTEGER)) FROM throughput_harness_daily"
            ),
            8
        );
        assert_eq!(
            sum(&queue, "SELECT sum(running) FROM throughput_writer_hourly"),
            if native_first { 20 } else { 50 }
        );
        fs::remove_file(path).unwrap();
        native();
        fs::write(
            queue.path("runs/native/ledger.jsonl"),
            "{\"model\":\"fixture-model\",\"tokens\":9}\n",
        )
        .unwrap();
        collect(
            &queue,
            ["2026-11-21T12:00:00Z", "2026-11-21T13:00:00Z"],
            &runs,
        );
        assert_eq!(
            sum(&queue, "SELECT count(*) FROM throughput_harness_session"),
            1
        );
        assert_eq!(
            sum(&queue, "SELECT count(*) FROM throughput_harness_daily"),
            0
        );
        assert_eq!(
            sum(&queue, "SELECT sum(running) FROM throughput_writer_hourly"),
            20
        );
    }
}

/// A fresh quiet inbox under USERPROFILE is readable even during a historical collection.
#[test]
fn collection_reads_quiet_inbox_from_userprofile() {
    let queue = Queue::new();
    Inbox::record(
        &queue.path(harness::INBOX),
        &[json!({"host":"offline"})],
        chrono::Utc::now().timestamp(),
    )
    .unwrap();
    let result = queue
        .cli()
        .env_remove("HOME")
        .env("USERPROFILE", queue.path("."))
        .args(["collect", REPO, PROJECT, "main", "keeper.json"])
        .args(WINDOW)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let output: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(output["sources"][harness::SOURCE]["state"], "empty");
    assert_eq!(sum(&queue, "SELECT json_extract(gaps,'$.offline.reason')='missing_page' FROM throughput_harness_coverage"), 1);
}

/// A session may supply transcript usage to one accepted part across collection windows.
#[test]
fn collection_claims_transcript_usage_once_across_accepted_parts() {
    let queue = Queue::new();
    let last = chrono::DateTime::parse_from_rfc3339(WINDOW[0])
        .unwrap()
        .timestamp();
    let page = Page {
        records: vec![Session {
            id: harness::session_tag("fixture writer"),
            repository: harness::repository_tag("github.com", REPO),
            started: Some(last - 90),
            last: Some(last - 30),
            ended: Some(last - 30),
            role: Some("implement".into()),
            model: Some("fixture-model".into()),
            tokens: Some(Tokens {
                total: 8,
                ..Tokens::default()
            }),
            ..Session::default()
        }],
        coverage: Coverage {
            complete: true,
            ..Coverage::default()
        },
    };
    Inbox::record(
        &queue.path(harness::INBOX),
        &[json!({
            "host":"fixture-node","readable":true,(harness::SOURCE):page
        })],
        chrono::Utc::now().timestamp(),
    )
    .unwrap();
    for (name, head) in [("first", &queue.merge_head), ("second", &queue.squash)] {
        fs::create_dir_all(queue.path(&format!("runs/{name}"))).unwrap();
        fs::write(
            queue.path(&format!("runs/{name}/record.json")),
            json!({
                "run_id":name,"run_kind":"native-codex","session_id":"fixture writer",
                "final_head":head,"review":{"head":head,"verdict":"ACCEPT","accepted_at":last}
            })
            .to_string(),
        )
        .unwrap();
    }
    fs::write(
        queue.path("runs/second/ledger.jsonl"),
        "{\"model\":\"fixture-model\"}\n",
    )
    .unwrap();
    let runs = [("PLANGRAPH_THROUGHPUT_RUNS", "runs")];
    for window in [["2026-11-21T11:00:00Z", "2026-11-21T11:15:00Z"], WINDOW] {
        let output = collect(&queue, window, &runs);
        assert!(!output.to_string().contains("fixture writer"));
        assert_eq!(
            sum(
                &queue,
                "SELECT coalesce(sum(tokens),0) FROM throughput_accept_part"
            ),
            8
        );
    }
    assert_eq!(
        sum(&queue, "SELECT count(*) FROM throughput_accept_part"),
        2
    );
    fs::write(
        queue.path("runs/second/ledger.jsonl"),
        "{\"model\":\"fixture-model\",\"tokens\":9}\n",
    )
    .unwrap();
    collect(&queue, WINDOW, &runs);
    assert_eq!(
        sum(&queue, "SELECT sum(tokens) FROM throughput_accept_part"),
        9
    );
}

/// The tick prepares old harness tables before a move can collide with a destination bucket.
#[test]
fn collection_rebuilds_legacy_session_rollups_on_repository_move() {
    let queue = Queue::new();
    collect(&queue, WINDOW, &[]);
    let db = queue.db();
    db.execute_batch(
        "DROP TRIGGER throughput_harness_daily_move;
         DROP TRIGGER throughput_harness_daily_collision;
         INSERT INTO throughput_harness_session VALUES
            ('former/repo','fixture-one',0,5,'fixture-node',
             '{\"id\":\"fixture-one\",\"last\":5,\"ended\":5,\"role\":\"implement\"}','5'),
            ('fixture/repo','fixture-two',0,5,'fixture-node',
             '{\"id\":\"fixture-two\",\"last\":5,\"ended\":5,\"role\":\"implement\"}','8');
         INSERT INTO throughput_harness_daily VALUES
            ('former/repo',0,'fixture-node','','implement','',5,1,5),
            ('fixture/repo',0,'fixture-node','','implement','',8,1,5);",
    )
    .unwrap();
    let result = queue
        .cli()
        .env("PLANGRAPH_THROUGHPUT_FORMER_REPO", "former/repo")
        .args(["tick", REPO, PROJECT, "main", "keeper.json"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        sum(&queue, "SELECT count(*) FROM throughput_harness_daily"),
        1
    );
    assert_eq!(
        sum(
            &queue,
            "SELECT CAST(tokens AS INTEGER) FROM throughput_harness_daily"
        ),
        13
    );
}

/// Observed writer time excludes the gap after a close and before the first resumed event.
#[test]
fn collection_excludes_observed_reopen_gap_from_writer_time() {
    let queue = Queue::new();
    let start = chrono::DateTime::parse_from_rfc3339(WINDOW[0])
        .unwrap()
        .timestamp();
    let now = chrono::Utc::now().timestamp();
    let mut session = Session {
        id: harness::session_tag("fixture writer"),
        repository: harness::repository_tag("github.com", REPO),
        started: Some(start + 5),
        last: Some(start + 55),
        ended: Some(start + 55),
        role: Some("implement".into()),
        ..Session::default()
    };
    let offer = |session: &Session, at| {
        Inbox::record(
            &queue.path(harness::INBOX),
            &[json!({
                "host":"fixture-node","readable":true,
                (harness::SOURCE):{"records":[session],"complete":true}
            })],
            at,
        )
        .unwrap();
    };
    offer(&session, now - 2);
    collect(&queue, WINDOW, &[]);
    session.last = Some(start + 7210);
    session.ended = None;
    offer(&session, now - 1);
    let window = ["2026-11-21T12:00:00Z", "2026-11-21T14:00:00Z"];
    collect(&queue, window, &[]);
    assert_eq!(
        sum(&queue, "SELECT sum(running) FROM throughput_writer_hourly"),
        50
    );
    session.last = Some(start + 7230);
    offer(&session, now);
    collect(&queue, window, &[]);
    assert_eq!(
        sum(&queue, "SELECT sum(running) FROM throughput_writer_hourly"),
        70
    );
}
