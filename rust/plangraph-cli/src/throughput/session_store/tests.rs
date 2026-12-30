use super::*;
use crate::throughput::run_sessions::Sessions;
use pg_worker_core::resource_history::harness::{Observation, Session, Tokens};

/// Store fixture observations without supplying any proof from landings.
pub(in crate::throughput) fn store(
    db: &Connection,
    repo: &str,
    now: i64,
    inputs: &Inputs,
) -> rusqlite::Result<BTreeSet<i64>> {
    store_with_landings(db, repo, now, inputs, (&[], &[]))
}

/// Collect fixture observations through the same store as the CLI.
fn collect(db: &Connection, repo: &str, now: i64, sessions: &mut Sessions) {
    let mut inputs = Inputs::default();
    let _ = inputs.sessions.insert(std::mem::take(sessions));
    store(db, repo, now, &inputs).unwrap();
    *sessions = inputs.sessions.take().unwrap();
}

/// A closed reread adds no pause, and delayed receipt of a continuation keeps its measured time.
#[test]
fn telemetry_sessions_distinguishes_reread_continuation_and_resume() {
    let db = Connection::open_in_memory().unwrap();
    let repo = "fixture/repo";
    let hour = super::super::HOUR;
    let resumed = 120 + hour + 10;
    let mut sessions = Sessions {
        rows: vec![Observation {
            host: "fixture-node".into(),
            observed: 0,
            writer_seen: true,
            session: Session {
                id: "fixture-session".into(),
                started: Some(5),
                role: Some("implement".into()),
                ..Session::default()
            },
        }],
        ..Sessions::default()
    };
    for (last, clock, settled, pauses) in [
        (100, 100 + hour, true, "[]".to_owned()),
        (100, 101 + hour, true, "[]".to_owned()),
        (120, 120 + hour, true, "[]".to_owned()),
        (
            resumed,
            121 + hour + 10,
            false,
            format!("[[120,{resumed}]]"),
        ),
        (
            resumed + 20,
            resumed + 20 + hour,
            true,
            format!("[[120,{resumed}]]"),
        ),
    ] {
        sessions.rows[0].observed = clock;
        sessions.rows[0].session.last = Some(last);
        collect(&db, repo, clock, &mut sessions);
        let stored = db.query_row(
            "SELECT summary->>'$.projection.settled', summary->'$.projection.pauses' FROM throughput_harness_session",
            [], |row| Ok((row.get::<_,bool>(0)?,row.get::<_,String>(1)?)),
        ).unwrap();
        assert_eq!(stored, (settled, pauses), "event {last} at {clock}");
    }
}

/// A repository key move rebuilds daily collisions from all surviving observations.
#[test]
fn telemetry_sessions_rebuild_daily_during_repository_move() {
    let db = Connection::open_in_memory().unwrap();
    let mut sessions = Sessions::default();
    for (repo, id, total) in [("former/repo", "first", 5), ("fixture/repo", "second", 8)] {
        sessions.rows = vec![Observation {
            host: "fixture-node".into(),
            observed: 6,
            writer_seen: true,
            session: Session {
                id: id.into(),
                last: Some(5),
                ended: Some(5),
                role: Some("implement".into()),
                tokens: Some(Tokens {
                    total,
                    ..Tokens::default()
                }),
                ..Session::default()
            },
        }];
        collect(&db, repo, 10, &mut sessions);
    }
    db.execute_batch(
        "BEGIN;
         DELETE FROM throughput_harness_daily WHERE repo='former/repo';
         UPDATE throughput_harness_session SET repo='fixture/repo' WHERE repo='former/repo';",
    )
    .unwrap();
    let totals: (i64, f64) = db
        .query_row(
            "SELECT samples, tokens FROM throughput_harness_daily",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(totals, (2, 13.0));
}

/// Reopening retracts the closed sample until it settles, preserving its earlier usage.
#[test]
fn telemetry_sessions_keep_role_and_day_for_each_measured_increment() {
    let db = Connection::open_in_memory().unwrap();
    let repo = "fixture/repo";
    let mut sessions = Sessions::default();
    sessions.rows.push(Observation {
        host: "fixture-node".into(),
        observed: DAY,
        writer_seen: false,
        session: Session {
            id: "fixture-session".into(),
            started: Some(2),
            last: Some(5),
            ended: Some(5),
            role: Some("review".into()),
            model: Some("first".into()),
            tokens: Some(Tokens {
                total: 42,
                ..Tokens::default()
            }),
            ..Session::default()
        },
    });
    let rows = || {
        db.prepare("SELECT day,role,model,tokens FROM throughput_harness_daily ORDER BY day")
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, f64>(3)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    collect(&db, repo, DAY, &mut sessions);
    assert_eq!(rows(), [(0, "review".into(), "first".into(), 42.0)]);
    let obs = &mut sessions.rows[0];
    obs.observed = DAY + 10;
    obs.session.last = Some(DAY + 10);
    obs.session.ended = None;
    obs.session.role = Some("coordinator".into());
    obs.session.model = Some("second".into());
    obs.session.tokens.as_mut().unwrap().total = 50;
    collect(&db, repo, DAY + 10, &mut sessions);
    assert!(rows().is_empty());
    let obs = &mut sessions.rows[0];
    obs.observed += 1;
    obs.session.ended = obs.session.last;
    collect(&db, repo, DAY + 11, &mut sessions);
    assert_eq!(
        rows(),
        [
            (0, "review".into(), "first".into(), 42.0),
            (DAY, "coordinator".into(), "second".into(), 8.0),
        ]
    );
}

/// A new observation fixes attribution even when its timestamps or usage went backwards.
#[test]
fn telemetry_sessions_correct_attribution_without_token_growth() {
    let db = Connection::open_in_memory().unwrap();
    let repo = "fixture/repo";
    let mut sessions = Sessions::default();
    sessions.rows.push(Observation {
        host: "fixture-node".into(),
        observed: 2 * DAY,
        writer_seen: true,
        session: Session {
            id: "fixture-session".into(),
            started: Some(DAY),
            last: Some(DAY + 5),
            ended: Some(DAY + 5),
            role: Some("implement".into()),
            tokens: Some(Tokens {
                total: 42,
                ..Tokens::default()
            }),
            ..Session::default()
        },
    });
    collect(&db, repo, 3 * DAY, &mut sessions);
    let obs = &mut sessions.rows[0];
    obs.observed += 1;
    obs.host = "other-node".into();
    obs.session.role = Some("review".into());
    obs.session.model = Some("fixture-model".into());
    obs.session.item = Some("fixture:REVIEW".into());
    obs.session.started = Some(2);
    obs.session.last = Some(5);
    obs.session.ended = Some(5);
    collect(&db, repo, 3 * DAY, &mut sessions);
    let obs = &mut sessions.rows[0];
    obs.observed += 1;
    obs.session.tokens = Some(Tokens {
        total: 30,
        ..Tokens::default()
    });
    collect(&db, repo, 3 * DAY, &mut sessions);
    let obs = &mut sessions.rows[0];
    obs.observed -= 2;
    obs.session.role = Some("implement".into());
    collect(&db, repo, 3 * DAY, &mut sessions);
    let rollups: Vec<_> = db
        .prepare("SELECT day, host, role, model, project, tokens FROM throughput_harness_daily")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, f64>(5)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        rollups,
        vec![(
            0,
            "other-node".into(),
            "review".into(),
            "fixture-model".into(),
            "fixture".into(),
            42.0
        )]
    );
    let summary: String = db
        .query_row(
            "SELECT summary FROM throughput_harness_session",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let saved: Session = serde_json::from_str(&summary).unwrap();
    assert_eq!(
        (saved.started, saved.last, saved.ended),
        (Some(2), Some(5), Some(5))
    );
    assert_eq!(saved.tokens.unwrap().total, 42);
}
