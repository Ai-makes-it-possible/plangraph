//! Read persisted collector sources and classify the current merge window.
use super::{settings, Context, Reading};
use crate::throughput::{
    self,
    sources::{State, COLLECTOR_LIMIT},
};
use rusqlite::{params, Connection, OpenFlags};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

pub(super) const SOURCES: &[&str] = &[
    "forge_lookup",
    "keeper_snapshot",
    "quota",
    "weekly_ci",
    "writer_records",
];

#[derive(PartialEq, Eq, Debug)]
pub(super) enum MergeActivity {
    Busy,
    Quiet,
    Unknown,
    Unavailable,
    CoverageUnreadable,
}

/// Read stored states and verify that there was coverage and no missing or observed merge.
pub(super) fn source_states(
    db: &Connection,
    repo: &str,
    clock: impl FnOnce() -> i64,
    reading: &mut Reading,
) -> rusqlite::Result<MergeActivity> {
    let mut statement = db.prepare(
        "SELECT name,state,last,checked FROM throughput_source WHERE repo COLLATE NOCASE=?1 ORDER BY checked",
    )?;
    let rows = statement
        .query_map([repo], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, i64>(3)?,
                ),
            ))
        })?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
    let now = clock();
    let activity = if rows
        .get("forge_lookup")
        .is_some_and(|(state, _, checked)| state == "ok" && super::fresh_timestamp(*checked, now))
    {
        match merge_activity(db, repo, now) {
            Ok(activity) => activity,
            Err(error) if sqlite_busy(&error) => return Err(error),
            Err(_) => MergeActivity::CoverageUnreadable,
        }
    } else {
        MergeActivity::Unavailable
    };
    let names: BTreeSet<_> = SOURCES
        .iter()
        .copied()
        .chain(rows.keys().map(String::as_str))
        .collect();
    for name in names {
        let subject = format!("source.{name}");
        let (reason, last) = match rows.get(name) {
            None => (Some("has no stored source state"), None),
            Some((state, last, checked)) => {
                let reason = match State::named(state) {
                    Some(State::Ok | State::Empty) if !super::fresh_timestamp(*checked, now) => {
                        Some("has an old or invalid collector reading")
                    }
                    Some(State::Ok | State::Empty) => None,
                    Some(State::NotSet) => Some("is not configured"),
                    Some(State::Unreadable) | None => Some("is unreadable"),
                    Some(State::Stale) => Some("is stale"),
                };
                (
                    reason,
                    last.or((name == "forge_lookup" && state == "ok").then_some(*checked)),
                )
            }
        };
        reading.record(&subject, name, reason, last);
    }
    Ok(activity)
}

/// Classify evidence only as far as the collector has published completed hours.
fn merge_activity(db: &Connection, repo: &str, now: i64) -> rusqlite::Result<MergeActivity> {
    let cutoff: Option<i64> = db.query_row(
        "SELECT MAX(through) FROM throughput_hourly
         WHERE repo COLLATE NOCASE=?1 AND through<=?2 AND through=bucket+3600",
        params![repo, now],
        |row| row.get(0),
    )?;
    let Some(cutoff) = cutoff.filter(|cutoff| *cutoff > now - COLLECTOR_LIMIT) else {
        return Ok(MergeActivity::Unknown);
    };
    let (covered, active): (bool, bool) = db.query_row(
        "SELECT (SELECT count(DISTINCT bucket) FROM throughput_hourly
         WHERE repo COLLATE NOCASE=?1 AND through>?2 AND through<=?3 AND through=bucket+3600)=3,
         EXISTS(SELECT 1 FROM throughput_landing_membership
         WHERE repo COLLATE NOCASE=?1 AND landed_at > ?2 AND landed_at < ?3)
         OR EXISTS(SELECT 1 FROM throughput_landing_membership_gap
         WHERE repo COLLATE NOCASE=?1 AND observed_at > ?2 AND observed_at < ?3 AND reason!='no_merged_pr')",
        params![repo, now - COLLECTOR_LIMIT, cutoff],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let landing_exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='landing' AND type='table')",
        [],
        |row| row.get(0),
    )?;
    let legacy_active = landing_exists
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM landing l WHERE l.repo COLLATE NOCASE=?1
             AND unixepoch(l.landed_at)>?2 AND unixepoch(l.landed_at)<?3
             AND EXISTS(SELECT 1 FROM throughput_hourly h WHERE h.repo COLLATE NOCASE=?1
                  AND unixepoch(l.landed_at)>=h.bucket AND unixepoch(l.landed_at)<h.through))",
            params![repo, now - COLLECTOR_LIMIT, cutoff],
            |row| row.get(0),
        )?;
    Ok(match (covered, active || legacy_active) {
        (_, true) => MergeActivity::Busy,
        (true, false) => MergeActivity::Quiet,
        (false, false) => MergeActivity::Unknown,
    })
}

pub(super) enum StoreError {
    Unreadable,
    Busy,
}

impl From<rusqlite::Error> for StoreError {
    /// Defer source observations when a concurrent collector owns the SQLite lock.
    fn from(error: rusqlite::Error) -> Self {
        if sqlite_busy(&error) {
            Self::Busy
        } else {
            Self::Unreadable
        }
    }
}

/// Recognize contention separately from missing or invalid telemetry evidence.
fn sqlite_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

/// Open the same landing database path as the publisher and read its active repository.
pub(super) fn sources(
    ctx: &Context<'_>,
    render: &BTreeMap<String, String>,
    reading: &mut Reading,
    clock: impl FnOnce() -> i64,
) -> Result<MergeActivity, StoreError> {
    let mut collector =
        settings(ctx, &ctx.home.join(throughput::ENV_FILE)).map_err(|_| StoreError::Unreadable)?;
    if let Some(data) = render
        .get("XDG_DATA_HOME")
        .or_else(|| ctx.env.get("XDG_DATA_HOME"))
    {
        collector
            .entry("XDG_DATA_HOME".into())
            .or_insert_with(|| data.clone());
    }
    let repo = render
        .get("PLANGRAPH_REPO")
        .or_else(|| collector.get("PLANGRAPH_THROUGHPUT_REPO"))
        .filter(|repo| !repo.is_empty())
        .ok_or(StoreError::Unreadable)?;
    let mut db = Connection::open_with_flags(
        throughput::database_path(ctx.home, &collector),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    db.busy_timeout(Duration::from_millis(150))?;
    let snapshot = db.transaction()?;
    let repo = throughput::repository_move::published_repo(&snapshot, &collector, repo)?;
    source_states(&snapshot, repo, clock, reading).map_err(StoreError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The next hour's lander row becomes activity only when the collector reaches that hour.
    #[test]
    fn telemetry_lander_activity_stops_at_collected_hours() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE throughput_hourly(repo,bucket,through);
             CREATE TABLE throughput_landing_membership(repo,landed_at);
             CREATE TABLE throughput_landing_membership_gap(repo,observed_at,reason);
             CREATE TABLE landing(repo,landed_at);
             INSERT INTO throughput_hourly VALUES ('Fixture/Repo',0,3600),
                ('Fixture/Repo',3600,7200),('Fixture/Repo',7200,10800);
             INSERT INTO landing VALUES('fixture/repo',datetime(11400,'unixepoch'));",
        )
        .unwrap();
        assert_eq!(
            merge_activity(&db, "fixture/repo", 12600).unwrap(),
            MergeActivity::Quiet
        );
        assert_eq!(
            merge_activity(&db, "fixture/repo", 14700).unwrap(),
            MergeActivity::Unknown
        );
        db.execute_batch("INSERT INTO throughput_hourly VALUES ('Fixture/Repo',10800,14400)")
            .unwrap();
        assert_eq!(
            merge_activity(&db, "fixture/repo", 14700).unwrap(),
            MergeActivity::Busy
        );
        db.execute_batch("ALTER TABLE landing RENAME COLUMN landed_at TO invalid")
            .unwrap();
        db.execute_batch(
            "CREATE TABLE throughput_source(repo,name,state,last,checked);
             INSERT INTO throughput_source VALUES('Fixture/Repo','forge_lookup','ok',14700,14700);",
        )
        .unwrap();
        let mut reading = Reading::default();
        assert_eq!(
            source_states(&db, "fixture/repo", || 14700, &mut reading).unwrap(),
            MergeActivity::CoverageUnreadable
        );
        assert!(reading
            .healthy
            .iter()
            .any(|subject| subject == "source.forge_lookup"));
        assert!(reading
            .signals
            .iter()
            .all(|signal| signal.subject != "source.forge_lookup"));
    }
}
