//! Reconcile session history and accepted transcript charges across repository names.
use super::super::{database::table_exists, report::accept_source};
use pg_worker_core::resource_history::harness::writer_role;
use rusqlite::{params, Connection, Row};
use serde_json::{json, Value};
#[cfg(unix)]
use std::ops::RangeInclusive;

pub(super) const ACCEPT: &str = "throughput_harness_accept";
pub(super) const LEGACY: &str = "throughput_harness_replaced";

/// Detect the producer's own incremental rollup triggers.
pub(super) fn producer_rollup(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema
          WHERE type='trigger' AND name='throughput_harness_daily_move')",
        [],
        |row| row.get(0),
    )
}

/// Check whether a legacy link identifies the measurement that replaced a session.
pub(in crate::throughput) fn keyed_replacements(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('throughput_harness_replaced') WHERE name='head')",
        [], |row| row.get(0),
    )
}

/// A replacement needs measured tokens in a captured hour.
fn measured_part(db: &Connection, repo: &str) -> rusqlite::Result<Option<String>> {
    if !table_exists(db, "throughput_hourly")? {
        return Ok(None);
    }
    let accepted = accept_source(db)?;
    Ok(Some(format!("FROM {accepted} a JOIN throughput_hourly h
        ON h.repo COLLATE NOCASE=a.repo AND h.bucket=(a.landed/3600)*3600 AND a.landed<h.through
        WHERE a.repo COLLATE NOCASE={repo} AND a.head=r.head AND typeof(a.tokens)='integer' AND a.tokens>=0")))
}

fn measured_head(db: &Connection, repo: &str) -> rusqlite::Result<String> {
    Ok(measured_part(db, repo)?
        .map_or_else(|| "0".into(), |part| format!("EXISTS(SELECT 1 {part})")))
}

/// Correlate a session row with the measured acceptance for a supported link table.
fn replacement(db: &Connection, table: &str, present: bool) -> rusqlite::Result<String> {
    if !present {
        return Ok("0".into());
    }
    Ok(format!(
        "EXISTS(SELECT 1 FROM {table} r
         WHERE r.repo COLLATE NOCASE=s.repo AND r.session_id=s.session_id AND {})",
        measured_head(db, "s.repo")?
    ))
}

/// Read the plotted token charge for each supported link table, or SQL NULL when absent.
#[cfg(unix)]
pub(in crate::throughput) fn session_replacements(
    db: &Connection,
    window: &RangeInclusive<i64>,
) -> rusqlite::Result<(String, String)> {
    let Some(part) = measured_part(db, "s.repo")? else {
        return Ok(("NULL".into(), "NULL".into()));
    };
    let (start, end) = (window.start(), window.end());
    let replacement = |table, present: bool| {
        if !present {
            return "NULL".into();
        }
        format!(
            "(SELECT (SELECT a.tokens {part} AND a.landed BETWEEN {start} AND {end})
          FROM {table} r WHERE r.repo COLLATE NOCASE=s.repo AND r.session_id=s.session_id)"
        )
    };
    Ok((
        replacement(ACCEPT, table_exists(db, ACCEPT)?),
        replacement(LEGACY, keyed_replacements(db)?),
    ))
}

/// A source link must move with its actual part measurement, which loses to a destination part.
pub(super) fn prune_part_collisions(db: &Connection, old: &str, new: &str) -> rusqlite::Result<()> {
    if table_exists(db, ACCEPT)? && table_exists(db, "throughput_accept_part")? {
        db.execute(
            "DELETE FROM throughput_harness_accept AS r
             WHERE r.repo COLLATE NOCASE IN (?1,?2) AND (
                NOT EXISTS(SELECT 1 FROM throughput_accept_part p WHERE p.repo COLLATE NOCASE=r.repo
                    AND p.head=r.head AND typeof(p.tokens)='integer' AND p.tokens>=0)
                OR (r.repo COLLATE NOCASE=?1 AND EXISTS(
                    SELECT 1 FROM throughput_accept_part p WHERE p.repo COLLATE NOCASE=?2 AND p.head=r.head))
             )",
            params![old, new],
        )?;
    }
    Ok(())
}

/// If two surviving parts charged the same session, keep the destination's charge.
pub(super) fn reconcile_charges(db: &Connection, old: &str, new: &str) -> rusqlite::Result<()> {
    if table_exists(db, "throughput_accept_part")? {
        db.execute(
            "UPDATE throughput_accept_part AS p SET tokens=NULL,model=NULL
             WHERE p.repo COLLATE NOCASE=?2 AND EXISTS(
                SELECT 1 FROM throughput_harness_accept s JOIN throughput_harness_accept d
                    ON d.repo COLLATE NOCASE=?2 AND d.session_id=s.session_id
                WHERE s.repo COLLATE NOCASE=?1 AND s.head=p.head AND s.head!=d.head)",
            params![old, new],
        )?;
    }
    Ok(())
}

/// Drop orphaned legacy links before resolving their destination collisions.
pub(super) fn reconcile_legacy(db: &Connection, old: &str, new: &str) -> rusqlite::Result<()> {
    if keyed_replacements(db)? {
        db.execute(
            &format!(
                "DELETE FROM throughput_harness_replaced AS r
                WHERE r.repo COLLATE NOCASE IN (?1,?2) AND NOT {}",
                measured_head(db, "?2")?
            ),
            params![old, new],
        )?;
    }
    Ok(())
}

struct SessionRow {
    day: i64,
    observed: i64,
    host: String,
    summary: Value,
    tokens: Option<String>,
}

impl SessionRow {
    /// Load a collision input while allowing a damaged destination to yield to a usable source.
    fn read(row: &Row<'_>, offset: usize) -> rusqlite::Result<Self> {
        let summary: String = row.get(offset + 3)?;
        Ok(Self {
            day: row.get(offset)?,
            observed: row.get(offset + 1)?,
            host: row.get(offset + 2)?,
            summary: serde_json::from_str(&summary).unwrap_or(Value::Null),
            tokens: row.get(offset + 4)?,
        })
    }

    /// Compare the actual measured totals, including the unsigned range stored as decimal text.
    fn total(&self) -> Option<u64> {
        self.tokens.as_deref()?.parse().ok()
    }

    /// Keep the chosen measurement's existing attribution, with the producer's legacy fallback.
    fn usage(&self) -> Value {
        if let Some(usage) = self
            .summary
            .pointer("/projection/usage")
            .filter(|value| value.is_array())
        {
            return usage.clone();
        }
        let Some((at, tokens)) = self.summary["last"].as_i64().zip(self.total()) else {
            return json!([]);
        };
        let role = &self.summary["role"];
        json!([{
            "at":at, "host":self.host, "model":self.summary["model"], "role":role,
            "writer":role.as_str().is_some_and(writer_role), "tokens":tokens,
            "project":self.summary["item"].as_str().and_then(|item| item.split_once(':')).map(|(project, _)| project),
        }])
    }
}

/// Put each merged row under its former key so the producer's delete and move triggers see both histories.
pub(super) fn merge_sessions(db: &Connection, old: &str, new: &str) -> rusqlite::Result<usize> {
    let mut select = db.prepare(
        "SELECT s.session_id,s.day,s.observed,s.host,s.summary,s.tokens,
                t.day,t.observed,t.host,t.summary,t.tokens
         FROM throughput_harness_session s JOIN throughput_harness_session t ON s.session_id=t.session_id
         WHERE s.repo COLLATE NOCASE=?1 AND t.repo COLLATE NOCASE=?2",
    )?;
    let rows = select
        .query_map(params![old, new], |row| {
            Ok((
                row.get::<_, String>(0)?,
                SessionRow::read(row, 1)?,
                SessionRow::read(row, 6)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut repaired = 0;
    for (id, source, target) in rows {
        if !source.summary.is_object() {
            continue;
        }
        let metadata = if !target.summary.is_object() || source.observed > target.observed {
            &source
        } else {
            &target
        };
        let measured = if !target.summary.is_object() || source.total() > target.total() {
            &source
        } else {
            &target
        };
        let mut summary = metadata.summary.clone();
        summary["tokens"] = measured.summary["tokens"].clone();
        if metadata.summary["projection"].is_object() || measured.summary["projection"].is_object()
        {
            summary["projection"]["usage"] = measured.usage();
            for field in ["native_time", "native_usage"] {
                summary["projection"][field] = json!(
                    source.summary["projection"][field] == true
                        || target.summary["projection"][field] == true
                );
            }
        }
        db.execute(
            "UPDATE throughput_harness_session SET day=?3,observed=?4,host=?5,summary=?6,tokens=?7
             WHERE repo COLLATE NOCASE=?1 AND session_id=?2",
            params![
                old,
                id,
                metadata.day,
                metadata.observed,
                metadata.host,
                summary.to_string(),
                measured.tokens
            ],
        )?;
        repaired += db.execute(
            "DELETE FROM throughput_harness_session WHERE repo COLLATE NOCASE=?1 AND session_id=?2",
            params![new, id],
        )?;
    }
    Ok(repaired)
}

/// Keep the original daily reconstruction for stores that predate the producer's rollup triggers.
pub(super) fn rebuild_legacy_totals(db: &Connection, repo: &str) -> rusqlite::Result<()> {
    if !table_exists(db, "throughput_harness_daily")? {
        return Ok(());
    }
    db.execute(
        "DELETE FROM throughput_harness_daily WHERE repo COLLATE NOCASE=?1",
        [repo],
    )?;
    db.execute(
        &format!(
            "INSERT INTO throughput_harness_daily
         SELECT ?1,day,host,coalesce(summary->>'model',''),coalesce(summary->>'role',''),
                coalesce(substr(summary->>'item',1,instr(summary->>'item',':')-1),''),
                total(tokens),count(*),max(summary->>'last')
         FROM throughput_harness_session s WHERE s.repo COLLATE NOCASE=?1
            AND tokens IS NOT NULL AND json_valid(summary) AND NOT ({})
         GROUP BY day,3,4,5,6",
            replacement(db, LEGACY, keyed_replacements(db)?)?
        ),
        [repo],
    )?;
    Ok(())
}
