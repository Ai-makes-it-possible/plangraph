use super::super::super::{config, probe_fake::FakeProbe};
use super::{source_store::source_states, *};
use crate::oversight::inbox::{Inbox, Reading as InboxReading};
use crate::throughput;
use rusqlite::{params, Connection};
use std::{collections::BTreeSet, fs, time::Duration};

const NOW: i64 = 21 * 86_400 + 13 * 3600;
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
        let withheld = if quiet { 5 } else { 0 };
        assert_eq!(reading.healthy.len() + count + withheld, CHARTS.len());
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
        source_states(&db, "fixture/repo", || NOW, &mut reading).unwrap();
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
    assert_eq!(
        source_states(&db, "fixture/repo", || NOW, &mut Reading::default()).unwrap(),
        MergeActivity::Quiet
    );
    db.execute("INSERT INTO throughput_landing_membership_gap VALUES ('fixture/repo',?1,'queue_association_unavailable')", [NOW - 1]).unwrap();
    assert_eq!(
        source_states(&db, "fixture/repo", || NOW, &mut Reading::default()).unwrap(),
        MergeActivity::Busy
    );
    let data = json!({"healthy":healthy.healthy});
    inbox.observe_with_known_absences(&inbox_reading, healthy.signals, false, &absences(&data));
    assert!(inbox.list("overseer", NOW).iter().all(|row| !row.is_open()));
}
struct Fixture {
    home: tempfile::TempDir,
    probe: FakeProbe,
    db: Connection,
    publication: PathBuf,
    now: i64,
}
impl Fixture {
    /// Supply real SQLite and publication files through check dispatch.
    fn new(now: i64) -> Self {
        let home = tempfile::tempdir().unwrap();
        let path = home.path();
        let output = path.join("out");
        let publication = output.join("site/current/telemetry.json");
        fs::create_dir_all(publication.parent().unwrap()).unwrap();
        let db_path = path.join("landing.sqlite3");
        let db = Connection::open(&db_path).unwrap();
        db.execute_batch(
            "CREATE TABLE throughput_source(repo,name,state,last,checked,PRIMARY KEY(repo,name));
             CREATE TABLE throughput_hourly(repo,bucket,through);
             CREATE TABLE throughput_landing_membership(repo,landed_at);
             CREATE TABLE throughput_landing_membership_gap(repo,observed_at,reason);
             CREATE TABLE landing(repo,landed_at);",
        )
        .unwrap();
        for name in SOURCES {
            db.execute(
                "INSERT INTO throughput_source VALUES('Fixture/Repo',?1,'ok',?2,?2)",
                params![name, now],
            )
            .unwrap();
        }
        let mut probe = FakeProbe::default();
        probe.file(
            path.join(".config/plangraph/render.env"),
            1,
            now,
            "; render settings\nPLANGRAPH_REPO=fixture/repo\n",
        );
        probe.commands.insert(
            "systemctl --user show plangraph-render.service --property=Environment --value".into(),
            (0, format!("PLANGRAPH_OUT={output:?}")),
        );
        probe.file(
            path.join(throughput::ENV_FILE),
            2,
            now,
            format!("PLANGRAPH_LANDING_DB={db_path:?}\nPLANGRAPH_THROUGHPUT_REPO=other/repo\n"),
        );
        Self {
            home,
            probe,
            db,
            publication,
            now,
        }
    }

    /// Seed a chart and set the publication time independently of its newest observation.
    fn publish(&self, merge_at: Option<i64>, stamp: i64) {
        let charts: Vec<_> = CHARTS
            .iter()
            .map(|(id, _, _, merge)| {
                let values: Vec<_> = (if *merge { merge_at } else { Some(self.now) })
                    .into_iter()
                    .map(|at| json!({"at":at,"value":1.0,"samples":1}))
                    .collect();
                json!({"id":id,"series":[{"values":values}]})
            })
            .collect();
        fs::write(&self.publication, json!({"charts":charts}).to_string()).unwrap();
        let time = UNIX_EPOCH + Duration::from_secs(stamp.try_into().unwrap());
        File::open(&self.publication)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(time))
            .unwrap();
    }

    /// Run either the registered dispatch or the actual telemetry evaluator.
    fn read(&self, dispatch: bool) -> Observation {
        let config = config::Config::parse(config::BUILTIN).unwrap();
        let ctx = Context {
            check: config.check.iter().find(|check| check.id == ID).unwrap(),
            config: &config,
            probe: &self.probe,
            env: &BTreeMap::new(),
            home: self.home.path(),
            host: "fixture",
            roles: &BTreeSet::from(["keeper".into()]),
            prior: json!({}),
            now: self.now,
            heartbeat_age: None,
        };
        if dispatch {
            super::super::evaluate(&ctx)
        } else {
            evaluate_with_clock(&ctx, || self.now)
        }
        .unwrap()
    }
}
/// The registered check signals a publication older than the limit and clears it on refresh.
#[test]
fn telemetry_dispatch_signals_old_publication() {
    let now = Utc::now().timestamp();
    let mut fixture = Fixture::new(now);
    for stamp in [now - COLLECTOR_LIMIT - 60, now + 3600] {
        fixture.publish(Some(now), stamp);
        let read = fixture.read(true);
        assert!(read.complete);
        assert_eq!(read.signals.len(), 1);
        assert_eq!(read.signals[0].subject, "publication");
    }
    fixture.publish(Some(now), now);
    fixture.now -= 1;
    let fresh = fixture.read(true);
    assert!(fresh.complete && fresh.signals.is_empty());
    assert!(super::super::known_absences(ID, &fresh.data).contains(&"publication"));
}

/// An unreadable source schema is reported even when publication and charts are healthy.
#[test]
fn telemetry_evaluate_reports_unreadable_store() {
    let fixture = Fixture::new(NOW);
    fixture.publish(Some(NOW), NOW);
    fixture
        .db
        .execute_batch("DROP TABLE throughput_source")
        .unwrap();
    let read = fixture.read(false);
    assert!(!read.complete);
    assert_eq!(read.signals.len(), SOURCES.len());
    assert!(read.signals.iter().all(
        |signal| signal.evidence["reason"] == "has an unreadable or unconfigured source store"
    ));
}
/// A collector timestamp must be recent and already elapsed.
#[test]
fn telemetry_evaluate_signals_old_source_reading() {
    let fixture = Fixture::new(NOW);
    fixture.publish(Some(NOW), NOW);
    for checked in [NOW - COLLECTOR_LIMIT - 1, NOW + 3600] {
        fixture
            .db
            .execute(
                "UPDATE throughput_source SET checked=?1 WHERE name='quota'",
                [checked],
            )
            .unwrap();
        let read = fixture.read(false);
        assert!(read.complete);
        assert_eq!(read.signals.len(), 1);
        assert_eq!(read.signals[0].subject, "source.quota");
        assert_eq!(
            read.signals[0].evidence["reason"],
            "has an old or invalid collector reading"
        );
    }
}
/// At 13:20 a 10:10 merge lies outside the chart freshness and quiet windows.
#[test]
fn telemetry_evaluate_uses_exact_merge_window() {
    let now = NOW + 20 * 60;
    let fixture = Fixture::new(now);
    let landing = NOW - 3 * 3600 + 10 * 60;
    for index in 1..=3 {
        let bucket = NOW - index * 3600;
        fixture
            .db
            .execute(
                "INSERT INTO throughput_hourly VALUES('Fixture/Repo',?1,?2)",
                params![bucket, bucket + 3600],
            )
            .unwrap();
    }
    fixture
        .db
        .execute(
            "INSERT INTO throughput_landing_membership VALUES('Fixture/Repo',?1)",
            [landing],
        )
        .unwrap();
    fixture.publish(Some(landing), now);
    assert!(fixture.read(false).signals.is_empty());
    fixture
        .db
        .execute(
            "UPDATE throughput_landing_membership SET landed_at=?1",
            [NOW - 60],
        )
        .unwrap();
    assert!(fixture
        .read(false)
        .signals
        .iter()
        .any(|signal| signal.subject == "chart.merged"));
}
/// At :02 the newest complete bucket may still be absent without evidence of a merge.
#[test]
fn telemetry_evaluate_withholds_missing_hour_before_collector_tick() {
    let now = NOW + 2 * 60;
    let fixture = Fixture::new(now);
    for index in [2, 3] {
        let bucket = NOW - index * 3600;
        fixture
            .db
            .execute(
                "INSERT INTO throughput_hourly VALUES('Fixture/Repo',?1,?2)",
                params![bucket, bucket + 3600],
            )
            .unwrap();
    }
    fixture.publish(None, now);
    assert!(fixture.read(false).signals.is_empty());
}
/// Preserve a longstanding chart finding through a quiet reading and clear it on fresh data.
#[test]
fn telemetry_evaluate_quiet_keeps_open_chart_until_fresh() {
    let now = Utc::now().timestamp();
    let fixture = Fixture::new(now);
    fixture.publish(None, now);
    let recipients = ["overseer".into()];
    let template = InboxReading {
        host: "fixture",
        check: ID,
        dedup: "<check>:<host>:<subject>",
        to: &recipients,
        now,
        period: 1800,
        clear_after: 1,
        probe: None,
    };
    let mut inbox = Inbox::default();
    inbox.observe(
        &InboxReading {
            now: now - 4 * 86_400,
            ..template
        },
        vec![Signal::new(
            "chart.merged",
            Severity::Warn,
            "has no recorded observations",
        )],
    );
    let quiet = fixture.read(true);
    inbox.observe_with_known_absences(
        &template,
        quiet.signals,
        quiet.complete,
        &super::super::known_absences(ID, &quiet.data),
    );
    assert!(inbox.list("overseer", now)[0].is_open());
    fixture.publish(Some(now), now);
    let fresh = fixture.read(true);
    inbox.observe_with_known_absences(
        &template,
        fresh.signals,
        fresh.complete,
        &super::super::known_absences(ID, &fresh.data),
    );
    assert!(!inbox.list("overseer", now)[0].is_open());
}
/// A concurrent SQLite writer defers the source reading without creating five findings.
#[test]
fn telemetry_evaluate_defers_contended_source_store() {
    let fixture = Fixture::new(NOW);
    fixture.publish(Some(NOW), NOW);
    fixture.db.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let read = fixture.read(false);
    assert!(!read.complete);
    assert!(read.signals.is_empty());
    fixture.db.execute_batch("ROLLBACK").unwrap();
    assert!(fixture.read(false).complete);
}
