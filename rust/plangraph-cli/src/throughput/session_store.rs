//! Retain session observations and project settled usage into UTC daily buckets.
use super::{
    database::table_exists,
    runs::{Inputs, NativeEvidence},
};
use pg_worker_core::resource_history::{
    harness::{best_tokens, writer_role, Observation, Session},
    DAY,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS throughput_harness_session(
    repo TEXT NOT NULL COLLATE NOCASE, session_id TEXT NOT NULL, day INTEGER NOT NULL,
    observed INTEGER NOT NULL, host TEXT NOT NULL, summary TEXT NOT NULL, tokens TEXT,
    PRIMARY KEY(repo,session_id)
);
CREATE INDEX IF NOT EXISTS throughput_harness_session_day ON throughput_harness_session(repo,day);
CREATE INDEX IF NOT EXISTS throughput_harness_session_id ON throughput_harness_session(session_id);
CREATE TABLE IF NOT EXISTS throughput_harness_daily(
    repo TEXT NOT NULL COLLATE NOCASE, day INTEGER NOT NULL, host TEXT NOT NULL,
    model TEXT NOT NULL, role TEXT NOT NULL, project TEXT NOT NULL, tokens REAL NOT NULL,
    samples INTEGER NOT NULL, observed INTEGER NOT NULL,
    PRIMARY KEY(repo,day,host,model,role,project)
);
CREATE TABLE IF NOT EXISTS throughput_harness_coverage(
    repo TEXT PRIMARY KEY COLLATE NOCASE, unknown INTEGER, skipped INTEGER, gaps TEXT
);
CREATE TABLE IF NOT EXISTS throughput_harness_diagnostics(
    repo TEXT PRIMARY KEY COLLATE NOCASE, former_unverified INTEGER,
    other_repository INTEGER, run_errors INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS throughput_harness_accept(
    repo TEXT NOT NULL COLLATE NOCASE, session_id TEXT NOT NULL, head TEXT NOT NULL,
    PRIMARY KEY(repo,session_id), UNIQUE(repo,head)
);";

#[derive(Deserialize, Serialize)]
struct Stored {
    #[serde(flatten)]
    session: Session,
    #[serde(default)]
    projection: Projection,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Projection {
    settled: bool,
    native_time: bool,
    native_usage: bool,
    usage: Vec<Usage>,
    pauses: Vec<[i64; 2]>,
}

#[derive(Deserialize, Serialize)]
struct Usage {
    at: i64,
    host: String,
    model: Option<String>,
    role: Option<String>,
    #[serde(default)]
    writer: bool,
    project: Option<String>,
    tokens: u64,
}

impl Usage {
    /// Attribute a measured increment to the evidence available on that observation.
    fn new(at: i64, host: &str, row: &Session, tokens: u64) -> Self {
        Self {
            at,
            host: host.to_owned(),
            model: row.model.clone(),
            role: row.role.clone(),
            writer: row.role.as_deref().is_some_and(writer_role),
            project: row
                .item
                .as_deref()
                .and_then(|item| item.split_once(':'))
                .map(|(project, _)| project.to_owned()),
            tokens,
        }
    }
}

/// Encode private observations and surface malformed stored data as a database error.
fn encode<T: Serialize>(value: &T) -> rusqlite::Result<String> {
    serde_json::to_string(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}

/// Read an existing observation, including the original single cumulative sample on upgrade.
fn decode(summary: &str, host: &str) -> rusqlite::Result<Stored> {
    let mut stored: Stored = serde_json::from_str(summary).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
    })?;
    if stored.projection.usage.is_empty() {
        if let (Some(at), Some(tokens)) = (stored.session.last, stored.session.tokens) {
            stored
                .projection
                .usage
                .push(Usage::new(at, host, &stored.session, tokens.total));
        }
    }
    Ok(stored)
}

/// A writer's known span, bounded by the last event if the session remains open.
fn writer_span(stored: &Stored) -> Option<(i64, i64)> {
    if stored.projection.native_time || !stored.session.role.as_deref().is_some_and(writer_role) {
        return None;
    }
    let start = stored.session.started?;
    let end = stored.session.ended.or(stored.session.last)?;
    (start < end).then_some((start, end))
}

/// Remember the latest metadata, monotonic token measurement, and independently proved native coverage.
fn update(
    old: Option<Stored>,
    observation: Option<&Observation>,
    now: i64,
    native: NativeEvidence,
    host: &str,
) -> Stored {
    let (previous, mut projection) = old
        .map(|row| (Some(row.session), row.projection))
        .unwrap_or_default();
    let mut session = observation
        .map(|row| row.session.clone())
        .or_else(|| previous.clone())
        .expect("new or stored observation");
    if let Some(previous) = &previous {
        session.tokens = best_tokens(session.tokens, previous.tokens);
        super::database_hours::record_pause(&mut projection.pauses, previous, &session, now);
    }
    projection.native_time |= native.time;
    projection.native_usage |= native.usage;
    projection.settled = session.closed_at(now).is_some();
    if let (Some(at), Some(tokens)) = (session.last, session.tokens) {
        let assigned = projection
            .usage
            .iter()
            .map(|usage| usage.tokens)
            .sum::<u64>();
        if projection.usage.is_empty() || tokens.total > assigned {
            projection
                .usage
                .push(Usage::new(at, host, &session, tokens.total - assigned));
        } else if let Some(delta) = projection.usage.last_mut().filter(|delta| {
            observation.is_some()
                && previous
                    .as_ref()
                    .and_then(|row| row.last)
                    .is_some_and(|last| at < last || (at == last && delta.at == last))
        }) {
            *delta = Usage::new(at, host, &session, delta.tokens);
        }
    }
    Stored {
        session,
        projection,
    }
}

/// Update a session and return old/new projected spans and every usage day affected by the change.
fn write_session(
    db: &Connection,
    repo: &str,
    id: &str,
    (observation, native, now): (Option<&Observation>, NativeEvidence, i64),
    days: &mut BTreeSet<i64>,
    hours: &mut BTreeSet<i64>,
) -> rusqlite::Result<()> {
    let old = db.query_row(
        "SELECT observed,host,summary FROM throughput_harness_session WHERE repo=?1 AND session_id=?2",
        params![repo, id],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)),
    ).optional()?;
    let observation =
        observation.filter(|row| old.as_ref().is_none_or(|old| row.observed >= old.0));
    let prior = old
        .as_ref()
        .map(|(_, host, summary)| decode(summary, host))
        .transpose()?;
    let (observed, host) = match (observation, &old) {
        (Some(row), _) => (row.observed, row.host.as_str()),
        (None, Some((observed, host, _))) => (*observed, host.as_str()),
        (None, None) => return Ok(()),
    };
    let previous_span = prior.as_ref().and_then(writer_span);
    let previous_days: BTreeSet<_> = prior
        .as_ref()
        .into_iter()
        .flat_map(|row| row.projection.usage.iter().map(|usage| day(usage.at)))
        .collect();
    let stored = update(prior, observation, now, native, host);
    let summary = encode(&stored)?;
    if old
        .as_ref()
        .is_some_and(|old| old.0 == observed && old.1 == host && old.2 == summary)
    {
        return Ok(());
    }
    db.execute(
        "INSERT INTO throughput_harness_session VALUES(?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT DO UPDATE SET day=excluded.day,observed=excluded.observed,host=excluded.host,
         summary=excluded.summary,tokens=excluded.tokens",
        params![
            repo,
            id,
            day(stored.session.last.unwrap_or(observed)),
            observed,
            host,
            summary,
            stored
                .session
                .tokens
                .map(|tokens| format!("{:020}", tokens.total))
        ],
    )?;
    if old
        .as_ref()
        .is_some_and(|old| old.1 == host && old.2 == summary)
    {
        return Ok(());
    }
    days.extend(previous_days);
    days.extend(stored.projection.usage.iter().map(|usage| day(usage.at)));
    if (previous_span != writer_span(&stored) || old.as_ref().is_some_and(|old| old.1 != host))
        && table_exists(db, "throughput_hourly")?
    {
        let mut query = db.prepare(
            "SELECT bucket FROM throughput_hourly
                 WHERE repo COLLATE NOCASE=?1 AND bucket<?3 AND through>?2 AND bucket>=?4",
        )?;
        for (start, end) in previous_span.into_iter().chain(writer_span(&stored)) {
            for row in query.query_map(
                params![
                    repo,
                    start,
                    end,
                    start.div_euclid(super::HOUR) * super::HOUR
                ],
                |row| row.get::<_, i64>(0),
            )? {
                hours.insert(row?);
            }
        }
    }
    Ok(())
}

/// Locate a timestamp's UTC day.
fn day(at: i64) -> i64 {
    at.div_euclid(DAY) * DAY
}

/// Store the observations and native coverage in the collector's transaction.
pub(super) fn store_with_landings(
    db: &Connection,
    repo: &str,
    now: i64,
    inputs: &Inputs,
    arrivals: (&[super::Arrival], &[super::Arrival]),
) -> rusqlite::Result<BTreeSet<i64>> {
    prepare_schema(db)?;
    let (observations, unknown) = super::run_sessions::storage_rows(db, repo, inputs, arrivals)?;
    super::run_sessions::store_coverage(db, repo, inputs, unknown)?;
    let mut days = BTreeSet::new();
    let mut hours = BTreeSet::new();
    let mut native = inputs.native_sessions.clone();
    for row in observations {
        let id = &row.session.id;
        let evidence = native.remove(id).unwrap_or_default();
        write_session(
            db,
            repo,
            id,
            (Some(row), evidence, now),
            &mut days,
            &mut hours,
        )?;
    }
    for (id, evidence) in native {
        if evidence.time || evidence.usage {
            write_session(db, repo, &id, (None, evidence, now), &mut days, &mut hours)?;
        }
    }
    let sql = roll_up("repo=?1", "day=?2", &format!("({BUCKET})=?2"));
    for day in days {
        db.execute(&sql.0, params![repo, day])?;
        db.execute(&sql.1, params![repo, day])?;
    }
    Ok(hours)
}

const BUCKET: &str = "(CAST(usage.value->>'at' AS INTEGER)/86400)*86400";
const USAGE: &str = "coalesce(summary->'$.projection.usage',
    json_array(json_object('at',summary->>'last','host',host,'model',summary->>'model',
    'role',summary->>'role','project',substr(summary->>'item',1,instr(summary->>'item',':')-1),
    'tokens',tokens)))";

/// Rebuild buckets from observed increments. The fallback also covers pre-increment rows on upgrade.
fn roll_up(repos: &str, daily_days: &str, usage_days: &str) -> (String, String) {
    let delete = format!("DELETE FROM throughput_harness_daily WHERE ({repos}) AND ({daily_days})");
    let insert = format!(
        "INSERT INTO throughput_harness_daily
         SELECT repo,{BUCKET},usage.value->>'host',coalesce(usage.value->>'model',''),
                coalesce(usage.value->>'role',''),coalesce(usage.value->>'project',''),
                total(usage.value->>'tokens'),count(DISTINCT session_id),max(usage.value->>'at')
         FROM throughput_harness_session CROSS JOIN json_each({USAGE}) AS usage
         WHERE ({repos}) AND ({usage_days}) AND usage.value->>'tokens' IS NOT NULL
           AND coalesce(summary->>'$.projection.settled',1)
           AND NOT (coalesce(summary->>'$.projection.native_usage',0)
                    AND coalesce(usage.value->>'writer',0))
         GROUP BY repo,{BUCKET},3,4,5,6"
    );
    (delete, insert)
}

/// Install storage and restore daily buckets inside a repository move as its session keys change.
pub(super) fn prepare_schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(SCHEMA)?;
    let old_usage = USAGE
        .replace("summary", "OLD.summary")
        .replace("'host',host", "'host',OLD.host")
        .replace("'tokens',tokens", "'tokens',OLD.tokens");
    let days = format!("(SELECT {BUCKET} FROM json_each({old_usage}) AS usage)");
    let (delete, insert) = roll_up(
        "repo IN (OLD.repo,NEW.repo)",
        &format!("day IN {days}"),
        &format!("({BUCKET}) IN {days}"),
    );
    let (delete_collision, insert_collision) = roll_up(
        "repo=OLD.repo OR repo IN (SELECT repo FROM throughput_harness_session WHERE session_id=OLD.session_id)",
        &format!("day IN {days}"), &format!("({BUCKET}) IN {days}"),
    );
    db.execute_batch(&format!(
        "CREATE TRIGGER IF NOT EXISTS throughput_harness_daily_move
         AFTER UPDATE OF repo ON throughput_harness_session WHEN OLD.repo != NEW.repo COLLATE NOCASE
         BEGIN {delete}; {insert}; END;
         CREATE TRIGGER IF NOT EXISTS throughput_harness_daily_collision
         AFTER DELETE ON throughput_harness_session
         BEGIN {delete_collision}; {insert_collision}; END;"
    ))
}

/// Read settled writer increments for a matching accepted part's first private usage claim.
pub(super) fn accepted_usage(
    db: &Connection,
    repo: &str,
    head: &str,
    tags: &[String],
) -> rusqlite::Result<Option<(String, String, u64)>> {
    let mut query = db.prepare(
        "SELECT host,summary FROM throughput_harness_session s
         WHERE s.repo=?1 AND s.session_id=?2
         AND coalesce(summary->>'$.projection.settled',1)
         AND NOT coalesce(summary->>'$.projection.native_usage',0)
         AND NOT EXISTS (SELECT 1 FROM throughput_harness_accept c
            WHERE c.repo=s.repo AND c.session_id=s.session_id AND c.head!=?3)",
    )?;
    for id in tags {
        let row = query
            .query_row(params![repo, id, head], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .optional()?;
        let Some((host, summary)) = row else { continue };
        let stored = decode(&summary, &host)?;
        let mut usage = stored
            .projection
            .usage
            .iter()
            .filter(|usage| usage.role.as_deref().is_some_and(writer_role));
        let Some(first) = usage.next() else { continue };
        let Some(model) = first.model.as_ref() else {
            continue;
        };
        let total = usage.try_fold(first.tokens, |total, usage| {
            if usage.model.as_ref() != Some(model) {
                return None;
            }
            total.checked_add(usage.tokens)
        });
        if let Some(total) = total.filter(|total| i64::try_from(*total).is_ok()) {
            return Ok(Some((id.clone(), model.clone(), total)));
        }
    }
    Ok(None)
}

#[cfg(test)]
pub(super) use tests::store;
#[cfg(test)]
mod tests;
