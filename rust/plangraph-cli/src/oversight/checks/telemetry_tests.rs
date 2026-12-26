use super::*;
use crate::oversight::inbox::{Inbox, Reading as InboxReading};

const NOW: i64 = 21 * 86_400 + 3600;

fn published(at: Option<i64>) -> Publication {
    let rows: Vec<_> = CHARTS
        .iter()
        .map(|(id, _, _, _)| {
            let values: Vec<_> = at
                .into_iter()
                .map(|at| json!({"at":at,"value":0.0,"samples":1}))
                .collect();
            json!({"id":id,"through":at,"series":[{"values":values}]})
        })
        .collect();
    serde_json::from_value(json!({"charts":rows})).unwrap()
}

/// Check healthy, empty, and old charts, including a weekly point and a quiet merge interval.
#[test]
fn telemetry_chart_alarms_follow_freshness_and_quiet_hours() {
    for (at, quiet, count) in [
        (Some(NOW), false, 0),
        (None, false, CHARTS.len()),
        (Some(NOW - COLLECTOR_LIMIT - 1), false, CHARTS.len() - 1),
        (None, true, CHARTS.len() - 5),
    ] {
        let mut reading = Reading::default();
        charts(&mut reading, &published(at), NOW, quiet);
        assert_eq!(reading.signals.len(), count);
        assert_eq!(reading.healthy.len(), CHARTS.len() - count);
    }
}

/// Verify that a missing or unreadable publication remains distinguishable.
#[test]
fn telemetry_publication_requires_a_readable_file() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("telemetry.json");
    assert_eq!(publication(&path).err(), Some(("is missing", None)));
    std::fs::write(&path, "broken JSON").unwrap();
    assert_eq!(publication(&path).err().unwrap().0, "is unreadable");
    std::fs::write(&path, r#"{"charts":[]}"#).unwrap();
    assert!(publication(&path).unwrap().0.is_some());
}

/// Name each failing source once, then clear its same finding after one healthy reading.
#[test]
fn telemetry_source_findings_keep_identity_and_clear() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE throughput_source(repo,name,state,last,checked,PRIMARY KEY(repo,name))",
    )
    .unwrap();
    for (name, state) in SOURCES
        .iter()
        .zip(["ok", "ok", "not_set", "stale", "unreadable"])
    {
        db.execute(
            "INSERT INTO throughput_source VALUES ('fixture/repo',?1,?2,?3,?4)",
            params![name, state, NOW - 3600, NOW],
        )
        .unwrap();
    }
    let observe = || {
        let mut reading = Reading::default();
        source_states(&db, "fixture/repo", NOW, &mut reading).unwrap();
        reading
    };
    let to = ["overseer".into()];
    let inbox_reading = InboxReading {
        host: "fixture",
        check: ID,
        dedup: "<check>:<host>:<subject>",
        to: &to,
        now: NOW,
        period: 1800,
        clear_after: 1,
        probe: None,
    };
    let mut inbox = Inbox::default();
    let broken = observe();
    assert_eq!(broken.signals.len(), 3);
    assert!(broken
        .signals
        .iter()
        .all(|signal| signal.evidence["last"] == NOW - 3600));
    inbox.observe(&inbox_reading, broken.signals);
    inbox.observe(&inbox_reading, observe().signals);
    let rows = inbox.list("overseer", NOW);
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.is_open()));

    db.execute("UPDATE throughput_source SET state='ok'", [])
        .unwrap();
    let healthy = observe();
    assert!(healthy.signals.is_empty());
    db.execute_batch(
        "CREATE TABLE throughput_hourly(repo,bucket,through);
        CREATE TABLE throughput_landing_membership(repo,landed_at);
        CREATE TABLE throughput_landing_membership_gap(repo,observed_at,reason);",
    )
    .unwrap();
    for offset in 1..=3 {
        let bucket = NOW - offset * 3600;
        db.execute(
            "INSERT INTO throughput_hourly VALUES ('fixture/repo',?1,?2)",
            params![bucket, bucket + 3600],
        )
        .unwrap();
    }
    assert!(source_states(&db, "fixture/repo", NOW, &mut Reading::default()).unwrap());
    db.execute("INSERT INTO throughput_landing_membership_gap VALUES ('fixture/repo',?1,'queue_association_unavailable')", [NOW - 1]).unwrap();
    assert!(!source_states(&db, "fixture/repo", NOW, &mut Reading::default()).unwrap());
    let data = json!({"healthy":healthy.healthy});
    inbox.observe_with_known_absences(&inbox_reading, healthy.signals, false, &absences(&data));
    assert!(inbox.list("overseer", NOW).iter().all(|row| !row.is_open()));
}
