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
}

/// Read stored states and verify that there was coverage and no missing or observed merge.
pub(super) fn source_states(
    db: &Connection,
    repo: &str,
    now: i64,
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
    let mut forge_healthy = false;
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
                    Some(State::Ok | State::Empty)
                        if *checked < 0 || now.saturating_sub(*checked) > COLLECTOR_LIMIT =>
                    {
                        Some("has an old or invalid collector reading")
                    }
                    Some(State::Ok | State::Empty) => None,
                    Some(State::NotSet) => Some("is not configured"),
                    Some(State::Unreadable) | None => Some("is unreadable"),
                    Some(State::Stale) => Some("is stale"),
                };
                if name == "forge_lookup" {
                    forge_healthy = state == "ok" && reason.is_none();
                }
                (
                    reason,
                    last.or((name == "forge_lookup" && state == "ok").then_some(*checked)),
                )
            }
        };
        reading.record(&subject, name, reason, last);
    }
    if !forge_healthy {
        return Ok(MergeActivity::Unavailable);
    }
    let (covered, active): (bool, bool) = db.query_row(
        "SELECT (SELECT count(DISTINCT bucket) FROM throughput_hourly
         WHERE repo COLLATE NOCASE=?1 AND through>?2 AND through<=?3 AND through=bucket+3600)=3,
         EXISTS(SELECT 1 FROM throughput_landing_membership
         WHERE repo COLLATE NOCASE=?1 AND landed_at > ?2 AND landed_at <= ?3)
         OR EXISTS(SELECT 1 FROM throughput_landing_membership_gap
         WHERE repo COLLATE NOCASE=?1 AND observed_at > ?2 AND observed_at <= ?3 AND reason!='no_merged_pr')",
        params![repo, now - COLLECTOR_LIMIT, now],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).or_else(|error| if sqlite_busy(&error) { Err(error) } else { Ok((false, false)) })?;
    let landing_exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='landing' AND type='table')",
        [],
        |row| row.get(0),
    )?;
    let legacy_active = landing_exists
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM landing WHERE repo COLLATE NOCASE=?1
         AND unixepoch(landed_at)>?2 AND unixepoch(landed_at)<=?3)",
            params![repo, now - COLLECTOR_LIMIT, now],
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
    let repo = throughput::repository_move::published_repo(&snapshot, &collector, repo);
    source_states(&snapshot, repo, ctx.now, reading).map_err(StoreError::from)
}
