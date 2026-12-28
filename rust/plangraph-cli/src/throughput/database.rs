use super::{
    runs::Inputs,
    sources::{self, Source},
    Arrival, Hour,
};
use rusqlite::{params, types::ValueRef, Connection, OpenFlags, TransactionBehavior};
use serde_json::{json, Map, Value};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};

pub(super) struct Db(pub PathBuf);

/// A row of the lander's `landing` table, as far as the join needs it.
pub(super) struct Landing {
    pub sha: String,
    pub at: i64,
    pub parts: Option<usize>,
    pub mode: Option<String>,
}

/// What the Keeper snapshot of one tick can say about closed items.
pub(super) struct Items {
    /// Whether the snapshot was read; without it the collected hours keep no item count.
    pub known: bool,
    /// Counts for earlier hours that were collected without a snapshot.
    pub older: BTreeMap<i64, u64>,
}

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS throughput_items_gap (
    repo TEXT NOT NULL, bucket INTEGER NOT NULL, PRIMARY KEY(repo,bucket)
);
CREATE TABLE IF NOT EXISTS throughput_hourly (
    repo TEXT NOT NULL, bucket INTEGER NOT NULL, through INTEGER NOT NULL,
    commits INTEGER NOT NULL, items_closed INTEGER NOT NULL, PRIMARY KEY(repo,bucket)
);
CREATE TABLE IF NOT EXISTS throughput_daily (
    repo TEXT NOT NULL, day TEXT NOT NULL, observed_seconds INTEGER NOT NULL,
    commits INTEGER NOT NULL, items_closed INTEGER NOT NULL, PRIMARY KEY(repo,day)
);
CREATE TABLE IF NOT EXISTS throughput_item_landing (
    repo TEXT NOT NULL, item TEXT NOT NULL, landed INTEGER NOT NULL, PRIMARY KEY(repo,item)
);
CREATE TABLE IF NOT EXISTS throughput_writer_hourly (
    repo TEXT NOT NULL, bucket INTEGER NOT NULL, through INTEGER NOT NULL, host TEXT NOT NULL,
    running INTEGER NOT NULL, measured INTEGER NOT NULL, active INTEGER NOT NULL,
    PRIMARY KEY(repo,bucket,host)
);
CREATE TABLE IF NOT EXISTS throughput_quota_window (
    repo TEXT NOT NULL, bucket INTEGER NOT NULL, through INTEGER NOT NULL, provider TEXT NOT NULL,
    account TEXT NOT NULL, window TEXT NOT NULL, reset INTEGER, remaining REAL,
    PRIMARY KEY(repo,bucket,provider,account,window)
);
CREATE TABLE IF NOT EXISTS throughput_train_join (
    repo TEXT NOT NULL, landed_sha TEXT NOT NULL, PRIMARY KEY(repo,landed_sha)
);
CREATE TABLE IF NOT EXISTS throughput_accept_part (
    repo TEXT NOT NULL, head TEXT NOT NULL, sha TEXT NOT NULL, landed INTEGER NOT NULL,
    seconds INTEGER NOT NULL, model TEXT, tokens INTEGER, commits INTEGER NOT NULL,
    legacy INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(repo,head)
);";

pub(in crate::throughput) fn database_error(error: rusqlite::Error) -> String {
    format!("landing database: {error}")
}

pub(in crate::throughput) fn query(
    connection: &Connection,
    sql: &str,
    repo: &str,
) -> Result<Vec<Value>, String> {
    let mut statement = connection.prepare(sql).map_err(database_error)?;
    let names: Vec<_> = statement
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let rows = statement
        .query_map([repo], |row| {
            let mut object = Map::new();
            for (index, name) in names.iter().enumerate() {
                let value = match row.get_ref(index)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(value) => json!(value),
                    ValueRef::Real(value) => json!(value),
                    ValueRef::Text(_) => json!(row.get::<_, String>(index)?),
                    ValueRef::Blob(_) => {
                        return Err(rusqlite::Error::InvalidColumnType(
                            index,
                            name.clone(),
                            rusqlite::types::Type::Blob,
                        ))
                    }
                };
                object.insert(name.clone(), value);
            }
            Ok(Value::Object(object))
        })
        .map_err(database_error)?;
    rows.collect::<rusqlite::Result<_>>()
        .map_err(database_error)
}

pub(in crate::throughput) fn table_exists(
    connection: &Connection,
    name: &str,
) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
        [name],
        |row| row.get(0),
    )
}

/// The table a report reads acceptances from: the part table, else the first collector's table read as parts
/// (so a database not yet collected since the upgrade still reports its history), else nothing.
pub(in crate::throughput) fn check_landing_schema(connection: &Connection) -> Result<(), String> {
    let mut statement = connection
        .prepare("SELECT name FROM pragma_table_info('landing') WHERE pk > 0 ORDER BY pk")
        .map_err(database_error)?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(database_error)?;
    let keys = rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(database_error)?;
    if keys != ["repo", "landed_sha"] {
        return Err("landing database must use the lander's (repo, landed_sha) schema".into());
    }
    Ok(())
}

impl Db {
    pub(in crate::throughput) fn open(&self, flags: OpenFlags) -> Result<Connection, String> {
        if !self.0.is_file() {
            return Err("landing database unavailable; initialize it through the lander".into());
        }
        let connection = Connection::open_with_flags(&self.0, flags).map_err(database_error)?;
        connection
            .busy_timeout(Duration::from_secs(30))
            .map_err(database_error)?;
        Ok(connection)
    }

    pub fn check_landing(&self) -> Result<(), String> {
        check_landing_schema(&self.open(OpenFlags::SQLITE_OPEN_READ_ONLY)?)
    }

    /// Return the latest collected cutoff, including when the collector has yet to write.
    pub fn through(&self, repo: &str) -> Result<Option<i64>, String> {
        Self::observed_through(&self.open(OpenFlags::SQLITE_OPEN_READ_ONLY)?, repo)
            .map_err(database_error)
    }

    /// Read the collector cutoff from an already-open snapshot.
    pub(super) fn observed_through(
        connection: &Connection,
        repo: &str,
    ) -> rusqlite::Result<Option<i64>> {
        if !table_exists(connection, "throughput_hourly")? {
            return Ok(None);
        }
        connection.query_row(
            "SELECT MAX(through) FROM throughput_hourly WHERE repo COLLATE NOCASE=?1",
            [repo],
            |row| row.get(0),
        )
    }

    /// The landings the lander recorded for `repo`, oldest first: landed SHA, landing time and the number of
    /// parts the lander says the train held and its landing mode (`None` when the table has no `mode` column).
    pub fn landings(&self, repo: &str) -> Result<Vec<Landing>, String> {
        let connection = self.open(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let has_mode: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('landing') WHERE name='mode')",
                [],
                |row| row.get(0),
            )
            .map_err(database_error)?;
        let mode = if has_mode { "mode" } else { "NULL" };
        let mut statement = connection
            .prepare(&format!(
                "SELECT landed_sha, unixepoch(landed_at) AS at, json_array_length(parts), {mode} FROM landing
                 WHERE repo COLLATE NOCASE=?1 AND unixepoch(landed_at) IS NOT NULL ORDER BY at, landed_sha"
            ))
            .map_err(database_error)?;
        let rows = statement
            .query_map([repo], |row| {
                Ok(Landing {
                    sha: row.get(0)?,
                    at: row.get(1)?,
                    parts: row.get(2)?,
                    mode: row.get(3)?,
                })
            })
            .map_err(database_error)?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(database_error)
    }

    /// Landings still waiting for a successful pull request lookup.
    pub fn pending_lookups(&self, repo: &str) -> Result<Vec<String>, String> {
        super::landings::pending(&self.open(OpenFlags::SQLITE_OPEN_READ_ONLY)?, repo)
    }

    /// Store one collection with its membership and quota evidence in a single transaction.
    pub fn store(
        &self,
        repo: &str,
        end: i64,
        hours: &BTreeMap<i64, Hour>,
        (arrivals, trains): (&[Arrival], &[Arrival]),
        (queue, selected, live): (
            &[super::landings::Observation],
            &[String],
            &[super::completions::Release],
        ),
        (inputs, items, sources): (&Inputs, &Items, &mut Vec<Source>),
    ) -> Result<(), String> {
        let first = hours.first_key_value().ok_or("no throughput hours")?.0;
        let earliest = items.older.keys().next().unwrap_or(first).min(first);
        let mut connection = self.open(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        check_landing_schema(&transaction)?;
        transaction.execute_batch(SCHEMA).map_err(database_error)?;
        let rebuild_daily = super::repository_move::index_keys(&transaction, "throughput_hourly")
            .map_err(database_error)?;
        for table in [
            "throughput_items_gap",
            "throughput_daily",
            "throughput_item_landing",
            "throughput_writer_hourly",
            "throughput_quota_window",
            "throughput_train_join",
            "throughput_accept_part",
        ] {
            super::repository_move::index_keys(&transaction, table).map_err(database_error)?;
        }
        Self::migrate_legacy(&transaction).map_err(database_error)?;
        Self::write_hours(&transaction, repo, end, hours, inputs, items.known)
            .map_err(database_error)?;
        Self::fill_items(&transaction, repo, &items.older).map_err(database_error)?;
        super::session_store::store(&transaction, repo, chrono::Utc::now().timestamp(), inputs)
            .map_err(database_error)?;
        sources.push(sources::weekly_ci(&transaction, repo, end)?);
        sources::store(&transaction, repo, chrono::Utc::now().timestamp(), sources)
            .map_err(database_error)?;
        super::subscriptions::store(&transaction, repo, *first..end, inputs.quota_rows())
            .map_err(database_error)?;
        super::landings::store(&transaction, repo, queue, selected).map_err(database_error)?;
        super::completions::store(&transaction, repo, live).map_err(database_error)?;
        Self::write_arrivals(&transaction, repo, arrivals, trains, inputs)
            .map_err(database_error)?;
        Self::roll_up_days(
            &transaction,
            (!rebuild_daily).then_some((repo, earliest, end - 1)),
        )
        .map_err(database_error)?;
        transaction.commit().map_err(database_error)
    }

    /// Refresh daily totals from the repaired hourly identity keys.
    fn roll_up_days(db: &Connection, window: Option<(&str, &i64, i64)>) -> rusqlite::Result<()> {
        let whole_history = "TRUE";
        let one_repo =
            "repo COLLATE NOCASE=?1 AND bucket BETWEEN (?2/86400)*86400 AND ((?3/86400)+1)*86400-1";
        let filter = if window.is_some() {
            one_repo
        } else {
            whole_history
        };
        let sql = format!(
            "INSERT INTO throughput_daily
             SELECT MIN(repo),date(bucket,'unixepoch'),SUM(through-bucket),SUM(commits),SUM(items_closed)
             FROM throughput_hourly WHERE {filter} GROUP BY repo COLLATE NOCASE,date(bucket,'unixepoch')
             ON CONFLICT DO UPDATE SET observed_seconds=excluded.observed_seconds,
                 commits=excluded.commits,items_closed=excluded.items_closed"
        );
        if let Some((repo, start, end)) = window {
            db.execute(&sql, params![repo, start, end])?;
        } else {
            db.execute(&sql, [])?;
        }
        Ok(())
    }

    /// Carry the samples of the first collector (one acceptance per landing, one percentage per provider) into
    /// the part and window tables; rows already there win, and the old tables are left as they are.
    fn migrate_legacy(connection: &Connection) -> rusqlite::Result<()> {
        // Once: a later collection of any window must not bring back a sample a verified part row has replaced.
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS throughput_meta (key TEXT PRIMARY KEY NOT NULL);",
        )?;
        if connection.execute(
            "INSERT OR IGNORE INTO throughput_meta VALUES('legacy_migrated')",
            [],
        )? == 0
        {
            return Ok(());
        }
        if table_exists(connection, "throughput_accept")? {
            connection.execute_batch(
                "INSERT OR IGNORE INTO throughput_accept_part(repo,head,sha,landed,seconds,model,tokens,commits,legacy)
                 SELECT repo,sha,sha,landed,seconds,model,tokens,commits,1 FROM throughput_accept;",
            )?;
        }
        if table_exists(connection, "throughput_quota_hourly")? {
            connection.execute_batch(
                "INSERT OR IGNORE INTO throughput_quota_window(repo,bucket,through,provider,account,window,reset,remaining)
                 SELECT repo,bucket,through,provider,'','',NULL,remaining FROM throughput_quota_hourly;",
            )?;
        }
        Ok(())
    }

    /// Upsert landed items and attributed acceptances against their logical repository keys.
    fn write_arrivals(
        connection: &Connection,
        repo: &str,
        arrivals: &[Arrival],
        trains: &[Arrival],
        inputs: &Inputs,
    ) -> rusqlite::Result<()> {
        let mut landing = connection.prepare(
            "INSERT INTO throughput_item_landing VALUES(?1,?2,?3)
            ON CONFLICT DO UPDATE SET landed=MIN(throughput_item_landing.landed,excluded.landed)",
        )?;
        // A commit that arrives on its own never replaces the row of the train that carried its part.
        let mut row = connection.prepare(
            "INSERT INTO throughput_accept_part(repo,head,sha,landed,seconds,model,tokens,commits)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
            ON CONFLICT DO UPDATE SET sha=excluded.sha,landed=excluded.landed,
            seconds=excluded.seconds,commits=excluded.commits,legacy=0,
            model=CASE WHEN excluded.tokens IS NULL AND throughput_accept_part.legacy=0
                AND throughput_accept_part.tokens IS NOT NULL THEN throughput_accept_part.model ELSE excluded.model END,
            tokens=coalesce(excluded.tokens,CASE WHEN throughput_accept_part.legacy=0 THEN throughput_accept_part.tokens END)
            WHERE ?9 OR throughput_accept_part.legacy=1 OR
              (throughput_accept_part.sha=excluded.sha AND throughput_accept_part.landed=excluded.landed)",
        )?;
        // Verified part rows replace the legacy sample of the same landing: it counted that landing once.
        let mut joined =
            connection.prepare("INSERT OR IGNORE INTO throughput_train_join VALUES(?1,?2)")?;
        let mut retire = connection
            .prepare("DELETE FROM throughput_accept_part WHERE repo COLLATE NOCASE=?1 AND sha=?2 AND legacy=1")?;
        for arrival in arrivals {
            for item in &arrival.items {
                landing.execute(params![repo, item, arrival.at])?;
            }
        }
        for (set, train) in [(arrivals, false), (trains, true)] {
            for arrival in set {
                let parts = inputs.accepted_parts(arrival);
                if let Some(heads) = &arrival.part_heads {
                    // The history shows as many part heads as the lander recorded parts, or nothing is attributed.
                    if arrival.parts != Some(heads.len()) || heads.is_empty() {
                        continue;
                    }
                    // Complete only when every part head has its accepted review.
                    if parts.len() == heads.len() {
                        joined.execute(params![repo, arrival.sha])?;
                    }
                }
                for (head, accepted) in &parts {
                    let written = row.execute(params![
                        repo,
                        head,
                        arrival.sha,
                        arrival.at,
                        accepted.seconds,
                        accepted.model,
                        accepted.tokens,
                        accepted.commits,
                        train
                    ])?;
                    if written > 0 && accepted.tokens.is_some() {
                        super::session_store::replace(connection, repo, arrival.at, accepted.run)?;
                    }
                }
                if !parts.is_empty() {
                    for (member, _) in &arrival.members {
                        retire.execute(params![repo, member])?;
                    }
                }
            }
        }
        Ok(())
    }
}
