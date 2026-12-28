//! Retain repository-scoped closed harness sessions and their daily totals in the landing database.
use super::{runs::Inputs, HOUR};
use pg_worker_core::resource_history::{harness::Session, DAY};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeSet;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS throughput_harness_session(
    repo TEXT NOT NULL COLLATE NOCASE, session_id TEXT NOT NULL, day INTEGER NOT NULL,
    observed INTEGER NOT NULL, host TEXT NOT NULL, summary TEXT NOT NULL, tokens TEXT,
    PRIMARY KEY(repo,session_id)
);
CREATE INDEX IF NOT EXISTS throughput_harness_session_day ON throughput_harness_session(repo,day);
CREATE INDEX IF NOT EXISTS throughput_harness_session_observed ON throughput_harness_session(repo,observed);
CREATE TABLE IF NOT EXISTS throughput_harness_daily(
    repo TEXT NOT NULL COLLATE NOCASE, day INTEGER NOT NULL, host TEXT NOT NULL,
    model TEXT NOT NULL, role TEXT NOT NULL, project TEXT NOT NULL, tokens REAL NOT NULL,
    samples INTEGER NOT NULL, observed INTEGER NOT NULL,
    PRIMARY KEY(repo,day,host,model,role,project)
);
CREATE TABLE IF NOT EXISTS throughput_harness_coverage(
    repo TEXT PRIMARY KEY COLLATE NOCASE, unknown INTEGER, skipped INTEGER
);";

const REPLACEMENTS: &str = "
CREATE TABLE IF NOT EXISTS throughput_harness_replaced(
    repo TEXT NOT NULL COLLATE NOCASE, session_id TEXT NOT NULL,
    PRIMARY KEY(repo,session_id)
);";

/// Claude has no end marker. Settle its observed usage after a full idle hour.
fn closed(row: &Session, now: i64) -> Option<i64> {
    let last = row.last.filter(|last| *last >= 0 && *last <= now)?;
    (row.ended.is_some_and(|end| (0..=last).contains(&end))
        || row.claude && now.saturating_sub(last) >= HOUR)
        .then_some(last)
}

/// Store the first closed observation per session and accept a later, larger total once.
pub(super) fn store(
    db: &Connection,
    repo: &str,
    now: i64,
    inputs: &Inputs,
) -> rusqlite::Result<()> {
    db.execute_batch(SCHEMA)?;
    db.execute_batch(REPLACEMENTS)?;
    let (unknown, skipped) = inputs.harness_coverage.unzip();
    db.execute(
        "INSERT INTO throughput_harness_coverage VALUES(?1,?2,?3)
         ON CONFLICT DO UPDATE SET unknown=excluded.unknown,skipped=excluded.skipped",
        params![
            repo,
            unknown,
            skipped.map(|count| count.min(i64::MAX as u64))
        ],
    )?;
    let mut days = BTreeSet::new();
    let mut upsert = db.prepare(
        "INSERT INTO throughput_harness_session SELECT ?1,?2,?3,?4,?5,?6,?7
         WHERE NOT EXISTS(SELECT 1 FROM throughput_harness_replaced WHERE repo=?1 AND session_id=?2)
         ON CONFLICT DO UPDATE SET observed=excluded.observed,summary=excluded.summary,
             tokens=excluded.tokens
         WHERE excluded.observed >= throughput_harness_session.observed
           AND excluded.tokens IS NOT NULL
           AND (throughput_harness_session.tokens IS NULL OR excluded.tokens > throughput_harness_session.tokens)
         RETURNING day",
    )?;
    for (host, row) in &inputs.harness_rows {
        let Some(last) = closed(row, now) else {
            continue;
        };
        // Equal-width decimals preserve integer ordering even above SQLite's signed range.
        let tokens = row.tokens.map(|tokens| format!("{:020}", tokens.total));
        let data = serde_json::to_string(row)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
        if let Some(day) = upsert
            .query_row(
                params![
                    repo,
                    row.id,
                    last.div_euclid(DAY) * DAY,
                    last,
                    host,
                    data,
                    tokens
                ],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
        {
            days.insert(day);
        }
    }
    for day in days {
        roll_up(db, repo, Some(day))?;
    }
    Ok(())
}

/// Retire harness usage after the native measurement is stored in a captured hour.
pub(super) fn replace(
    db: &Connection,
    repo: &str,
    landed: i64,
    run: &serde_json::Value,
) -> rusqlite::Result<()> {
    let mut mark = db.prepare(
        "INSERT OR IGNORE INTO throughput_harness_replaced
         SELECT ?1,?2 WHERE EXISTS(
             SELECT 1 FROM throughput_hourly WHERE repo COLLATE NOCASE=?1 AND bucket=(?3/3600)*3600 AND ?3 < through
         )",
    )?;
    let mut remove = db.prepare(
        "DELETE FROM throughput_harness_session WHERE repo=?1 AND session_id=?2 RETURNING day",
    )?;
    for id in super::run_sessions::session_tags(run) {
        if mark.execute(params![repo, id, landed])? > 0 {
            if let Some(day) = remove
                .query_row(params![repo, id], |row| row.get(0))
                .optional()?
            {
                roll_up(db, repo, Some(day))?;
            }
        }
    }
    Ok(())
}

/// Recompute a changed UTC bucket, or all buckets after moving former repository rows.
pub(super) fn roll_up(db: &Connection, repo: &str, day: Option<i64>) -> rusqlite::Result<()> {
    if day.is_none() {
        // A repository move can encounter a store written before replacement tracking.
        db.execute_batch(REPLACEMENTS)?;
    }
    db.execute(
        "DELETE FROM throughput_harness_daily WHERE repo=?1 AND (?2 IS NULL OR day=?2)",
        params![repo, day],
    )?;
    db.execute(
        "INSERT INTO throughput_harness_daily
         SELECT repo,day,host,coalesce(summary->>'model',''),coalesce(summary->>'role',''),
                coalesce(substr(summary->>'item',1,instr(summary->>'item',':')-1),''),
                total(tokens),count(*),max(observed)
         FROM throughput_harness_session s WHERE repo=?1 AND (?2 IS NULL OR day=?2) AND tokens IS NOT NULL
         AND NOT EXISTS(SELECT 1 FROM throughput_harness_replaced r WHERE r.repo=s.repo AND r.session_id=s.session_id)
         GROUP BY day,3,4,5,6",
        params![repo, day],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::throughput::{
        database::{Db, Items},
        Arrival, Hour,
    };
    use pg_worker_core::resource_history::harness::{session_tag, Tokens};
    use serde_json::json;
    use std::collections::BTreeMap;

    /// The rename path can roll up earlier stores before their next collection.
    #[test]
    fn telemetry_sessions_roll_up_a_pre_replacement_database() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute(
            "INSERT INTO throughput_harness_session VALUES(?1,'fixture',0,60,'node','{}','42')",
            ["fixture/repo"],
        )
        .unwrap();
        roll_up(&db, "fixture/repo", None).unwrap();
        let total: f64 = db
            .query_row("SELECT tokens FROM throughput_harness_daily", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(total, 42.0);
    }

    /// Native records with no stored usage leave the harness total available across ticks.
    #[test]
    fn telemetry_sessions_retire_only_after_a_replacement_measurement() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("landing.db");
        let db = Db(path.clone());
        let inspect = Connection::open(path).unwrap();
        inspect
            .execute_batch(
                "CREATE TABLE landing(repo,landed_sha,parts,PRIMARY KEY(repo,landed_sha));",
            )
            .unwrap();
        let repo = "fixture/repo";
        let id = session_tag("fixture-writer");
        let session = Session {
            id: id.clone(),
            started: Some(30),
            last: Some(60),
            ended: Some(60),
            tokens: Some(Tokens {
                total: 42,
                ..Tokens::default()
            }),
            ..Session::default()
        };
        let mut inputs = Inputs {
            harness_rows: vec![("fixture-node".into(), session)],
            ..Inputs::default()
        };
        let mut record = json!({"run_kind":"native-codex","session_id":"fixture-writer",
            "final_head":"reviewed","review":{"head":"reviewed","verdict":"ACCEPT","accepted_at":90}});
        let arrival = Arrival {
            sha: "landed".into(),
            at: 100,
            commits: 1,
            members: vec![("reviewed".into(), vec![])],
            items: vec![],
            parts: None,
            part_heads: None,
        };
        let tick = |inputs: &Inputs, arrivals: &[Arrival]| {
            db.store(
                repo,
                HOUR,
                &BTreeMap::from([(0, Hour::default())]),
                (arrivals, &[]),
                (&[], &[], &[]),
                (
                    inputs,
                    &Items {
                        known: true,
                        older: BTreeMap::new(),
                    },
                    &mut vec![],
                ),
            )
            .unwrap()
        };
        let harness = || {
            inspect
                .query_row(
                    "SELECT coalesce(sum(tokens),0) FROM throughput_harness_daily",
                    [],
                    |row| row.get::<_, f64>(0),
                )
                .unwrap()
        };
        let measured = || {
            inspect
                .query_row(
                    "SELECT tokens FROM throughput_accept_part WHERE head='reviewed'",
                    [],
                    |row| row.get::<_, Option<u64>>(0),
                )
                .unwrap()
        };
        tick(&inputs, &[]);
        assert_eq!(harness(), 42.0);
        inputs.harness_rows.clear();
        inputs.records.insert("fixture-run".into(), record.clone());
        tick(&inputs, &[]);
        assert_eq!(harness(), 42.0);
        tick(&inputs, std::slice::from_ref(&arrival));
        assert_eq!(measured(), None);
        assert_eq!(harness(), 42.0);
        record["throughput_attempts"] = json!([{"model":"fixture-model","tokens":50}]);
        inputs.records.insert("fixture-run".into(), record);
        tick(&inputs, std::slice::from_ref(&arrival));
        assert_eq!(measured(), Some(50));
        assert_eq!(harness(), 0.0);
        inputs.records.clear();
        inputs.harness_rows.push((
            "fixture-node".into(),
            Session {
                id,
                started: Some(30),
                last: Some(60),
                ended: Some(60),
                tokens: Some(Tokens {
                    total: 42,
                    ..Tokens::default()
                }),
                ..Session::default()
            },
        ));
        tick(&inputs, &[]);
        assert_eq!(measured(), Some(50));
        assert_eq!(harness(), 0.0);
    }
}
