//! Store repository-scoped closed sessions and their daily attribution.
use super::run_sessions::Sessions;
use pg_worker_core::resource_history::DAY;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeSet;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS throughput_harness_session(
    repo TEXT NOT NULL COLLATE NOCASE, session_id TEXT NOT NULL, day INTEGER NOT NULL,
    observed INTEGER NOT NULL, host TEXT NOT NULL, summary TEXT NOT NULL, tokens TEXT,
    PRIMARY KEY(repo,session_id)
);
CREATE INDEX IF NOT EXISTS throughput_harness_session_day ON throughput_harness_session(repo,day);
CREATE TABLE IF NOT EXISTS throughput_harness_daily(
    repo TEXT NOT NULL COLLATE NOCASE, day INTEGER NOT NULL, host TEXT NOT NULL,
    model TEXT NOT NULL, role TEXT NOT NULL, project TEXT NOT NULL, tokens REAL NOT NULL,
    samples INTEGER NOT NULL, observed INTEGER NOT NULL,
    PRIMARY KEY(repo,day,host,model,role,project)
);
CREATE TABLE IF NOT EXISTS throughput_harness_coverage(
    repo TEXT PRIMARY KEY COLLATE NOCASE, unknown INTEGER, skipped INTEGER, gaps TEXT
);";

/// Upsert closed sessions by controller receipt time, preserving cumulative token totals.
pub(super) fn store(
    db: &Connection,
    repo: &str,
    now: i64,
    sessions: Option<&Sessions>,
) -> rusqlite::Result<()> {
    db.execute_batch(SCHEMA)?;
    let coverage = sessions
        .map(|sessions| serde_json::to_string(&sessions.coverage))
        .transpose()
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    db.execute(
        "INSERT INTO throughput_harness_coverage VALUES(?1,?2,?3,?4)
         ON CONFLICT DO UPDATE SET unknown=excluded.unknown,skipped=excluded.skipped,gaps=excluded.gaps",
        params![repo, sessions.map(|s| s.unknown),
            sessions.map(|s| s.skipped.min(i64::MAX as u64)), coverage],
    )?;
    let Some(sessions) = sessions else {
        return Ok(());
    };
    let mut days = BTreeSet::new();
    let mut previous =
        db.prepare("SELECT day FROM throughput_harness_session WHERE repo=?1 AND session_id=?2")?;
    let mut upsert = db.prepare(
        "INSERT INTO throughput_harness_session VALUES(?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT DO UPDATE SET observed=excluded.observed,day=excluded.day,host=excluded.host,
             summary=CASE WHEN excluded.tokens >= tokens OR tokens IS NULL THEN excluded.summary
                          ELSE json_set(excluded.summary,'$.tokens',summary->'tokens') END,
             tokens=CASE WHEN excluded.tokens >= tokens OR tokens IS NULL THEN excluded.tokens
                         ELSE tokens END
         WHERE excluded.observed >= throughput_harness_session.observed
         RETURNING day",
    )?;
    for observation in &sessions.rows {
        let row = &observation.session;
        let Some(last) = row.closed_at(now) else {
            continue;
        };
        // Equal-width decimals preserve integer ordering even above SQLite's signed range.
        let tokens = row.tokens.map(|tokens| format!("{:020}", tokens.total));
        let data = serde_json::to_string(row)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
        let old_day = previous
            .query_row(params![repo, row.id], |row| row.get::<_, i64>(0))
            .optional()?;
        if old_day.is_none() && !observation.writer_seen {
            continue;
        }
        if let Some(day) = upsert
            .query_row(
                params![
                    repo,
                    row.id,
                    last.div_euclid(DAY) * DAY,
                    observation.observed,
                    observation.host,
                    data,
                    tokens
                ],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
        {
            days.extend(old_day);
            days.insert(day);
        }
    }
    for day in days {
        roll_up(db, repo, day)?;
    }
    Ok(())
}

/// Recompute both old and new UTC buckets when an observation moves attribution.
fn roll_up(db: &Connection, repo: &str, day: i64) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM throughput_harness_daily WHERE repo=?1 AND day=?2",
        params![repo, day],
    )?;
    db.execute(
        "INSERT INTO throughput_harness_daily
         SELECT repo,day,host,coalesce(summary->>'model',''),coalesce(summary->>'role',''),
                coalesce(substr(summary->>'item',1,instr(summary->>'item',':')-1),''),
                total(tokens),count(*),max(summary->>'last')
         FROM throughput_harness_session WHERE repo=?1 AND day=?2 AND tokens IS NOT NULL
         GROUP BY day,3,4,5,6",
        params![repo, day],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_worker_core::resource_history::harness::{Observation, Session, Tokens};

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
        store(&db, repo, 3 * DAY, Some(&sessions)).unwrap();
        let obs = &mut sessions.rows[0];
        obs.observed += 1;
        obs.host = "other-node".into();
        obs.session.role = Some("review".into());
        obs.session.model = Some("fixture-model".into());
        obs.session.item = Some("fixture:REVIEW".into());
        obs.session.started = Some(2);
        obs.session.last = Some(5);
        obs.session.ended = Some(5);
        store(&db, repo, 3 * DAY, Some(&sessions)).unwrap();
        let obs = &mut sessions.rows[0];
        obs.observed += 1;
        obs.session.tokens = Some(Tokens {
            total: 30,
            ..Tokens::default()
        });
        store(&db, repo, 3 * DAY, Some(&sessions)).unwrap();
        let obs = &mut sessions.rows[0];
        obs.observed -= 2;
        obs.session.role = Some("implement".into());
        store(&db, repo, 3 * DAY, Some(&sessions)).unwrap();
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
}
