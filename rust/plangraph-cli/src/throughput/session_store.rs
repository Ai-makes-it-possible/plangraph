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
    let mut remove = db.prepare(
        "DELETE FROM throughput_harness_session WHERE repo=?1 AND session_id=?2 RETURNING day",
    )?;
    for id in &inputs.native_sessions {
        if let Some(day) = remove
            .query_row(params![repo, id], |row| row.get::<_, i64>(0))
            .optional()?
        {
            days.insert(day);
        }
    }
    let mut upsert = db.prepare(
        "INSERT INTO throughput_harness_session VALUES(?1,?2,?3,?4,?5,?6,?7)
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

/// Recompute a changed UTC bucket, or all buckets after moving former repository rows.
pub(super) fn roll_up(db: &Connection, repo: &str, day: Option<i64>) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM throughput_harness_daily WHERE repo=?1 AND (?2 IS NULL OR day=?2)",
        params![repo, day],
    )?;
    db.execute(
        "INSERT INTO throughput_harness_daily
         SELECT repo,day,host,coalesce(summary->>'model',''),coalesce(summary->>'role',''),
                coalesce(substr(summary->>'item',1,instr(summary->>'item',':')-1),''),
                total(tokens),count(*),max(observed)
         FROM throughput_harness_session WHERE repo=?1 AND (?2 IS NULL OR day=?2) AND tokens IS NOT NULL
         GROUP BY day,3,4,5,6",
        params![repo, day],
    )?;
    Ok(())
}
