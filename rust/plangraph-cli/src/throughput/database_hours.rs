//! Hourly rows of one collection, and the hours that have no item count yet.
use super::{
    database::{check_landing_schema, database_error, query, table_exists, Db},
    run_sources::writer_intervals,
    runs::{seconds, writer_record, Inputs, WriterTime},
    Hour, HOUR,
};
use pg_worker_core::resource_history::harness::{session_tag, Session};
use rusqlite::{params, Connection, OpenFlags, Statement, TransactionBehavior};
use std::collections::{BTreeMap, BTreeSet};

impl Db {
    /// Validate the lander's schema and enable harness rollups before any repository move.
    pub fn check_landing(&self) -> Result<(), String> {
        let db = self.open(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        check_landing_schema(&db)?;
        let needs_upgrade = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='throughput_harness_session')
                AND NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='throughput_harness_daily_move')",
            [], |row| row.get::<_, bool>(0)
        ).map_err(database_error)?;
        if needs_upgrade {
            let mut db = self.open(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            let upgrade = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(database_error)?;
            super::session_store::prepare_schema(&upgrade).map_err(database_error)?;
            upgrade.commit().map_err(database_error)?;
        }
        Ok(())
    }

    /// Hours before `start` that still have no item count, oldest first.
    pub fn unmeasured_hours(&self, repo: &str, start: i64) -> Result<Vec<i64>, String> {
        let connection = self.open(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        if !table_exists(&connection, "throughput_items_gap").map_err(database_error)? {
            return Ok(Vec::new());
        }
        let rows = query(
            &connection,
            &format!(
                "SELECT bucket FROM throughput_items_gap
                 WHERE repo COLLATE NOCASE=?1 AND bucket<{start} ORDER BY bucket"
            ),
            repo,
        )?;
        Ok(rows
            .iter()
            .filter_map(|row| row["bucket"].as_i64())
            .collect())
    }

    /// Update hour watermarks and both timing sources together.
    pub(super) fn write_hours(
        connection: &Connection,
        repo: &str,
        end: i64,
        hours: &BTreeMap<i64, Hour>,
        inputs: &Inputs,
        (items_known, mut writer_hours): (bool, BTreeSet<i64>),
    ) -> rusqlite::Result<()> {
        // An hour that moves forward without a snapshot has no item count until one fills it.
        let mut unmeasured = connection.prepare(
            "INSERT OR IGNORE INTO throughput_items_gap SELECT ?1,?2 WHERE NOT EXISTS(
                SELECT 1 FROM throughput_hourly WHERE repo COLLATE NOCASE=?1 AND bucket=?2 AND through>=?3)",
        )?;
        let mut measured = connection.prepare(
            "DELETE FROM throughput_items_gap WHERE repo COLLATE NOCASE=?1 AND bucket=?2",
        )?;
        let mut hour = connection.prepare("INSERT INTO throughput_hourly VALUES(?1,?2,?3,?4,?5)
            ON CONFLICT DO UPDATE SET through=excluded.through, commits=excluded.commits,
            items_closed=CASE WHEN ?6 THEN excluded.items_closed ELSE throughput_hourly.items_closed END
            WHERE excluded.through >= throughput_hourly.through")?;
        let mut quota = connection.prepare(
            "INSERT INTO throughput_quota_window VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
            ON CONFLICT DO UPDATE SET through=excluded.through,
            reset=excluded.reset,remaining=excluded.remaining
            WHERE excluded.through >= throughput_quota_window.through",
        )?;
        for (&bucket, value) in hours {
            let through = end.min(bucket + HOUR);
            if !items_known {
                unmeasured.execute(params![repo, bucket, through])?;
            }
            let written = hour.execute(params![
                repo,
                bucket,
                through,
                value.commits,
                value.items_closed,
                items_known
            ])?;
            if items_known && written > 0 {
                measured.execute(params![repo, bucket])?;
            }
            writer_hours.insert(bucket);
            for row in inputs.quota(through - 1) {
                quota.execute(params![
                    repo,
                    bucket,
                    through,
                    row.provider,
                    row.account,
                    row.window,
                    row.reset,
                    row.remaining
                ])?;
            }
        }
        write_writer_hours(connection, repo, inputs, writer_hours)
    }

    /// Count items for earlier hours once a snapshot can be read again.
    pub(super) fn fill_items(
        connection: &Connection,
        repo: &str,
        older: &BTreeMap<i64, u64>,
    ) -> rusqlite::Result<()> {
        for (bucket, count) in older {
            connection.execute(
                "UPDATE throughput_hourly SET items_closed=?3 WHERE repo COLLATE NOCASE=?1 AND bucket=?2",
                params![repo, bucket, count],
            )?;
            connection.execute(
                "DELETE FROM throughput_items_gap WHERE repo COLLATE NOCASE=?1 AND bucket=?2",
                params![repo, bucket],
            )?;
        }
        Ok(())
    }
}

/// Clip a measured span to the portion of the hour that has been observed.
fn overlap(start: i64, end: i64, hour: i64, cutoff: i64) -> i64 {
    end.min(cutoff)
        .min(hour + HOUR)
        .saturating_sub(start.max(hour))
        .max(0)
}

/// Infer a gap only if the old session was already closed at the next event.
pub(super) fn record_pause(
    pauses: &mut Vec<[i64; 2]>,
    previous: &Session,
    next: &Session,
    now: i64,
) {
    let Some(resumed) = next.last.filter(|at| *at <= now) else {
        return;
    };
    let Some(last) = previous.closed_at(resumed).filter(|at| *at < resumed) else {
        return;
    };
    let resumed = next
        .started
        .filter(|start| *start > last)
        .unwrap_or(resumed);
    let paused = previous.ended.unwrap_or(last);
    let paused = pauses.last().map_or(paused, |prior| paused.max(prior[1]));
    if paused < resumed {
        pauses.push([paused, resumed]);
    }
}

impl Inputs {
    /// Save each observed native attempt so an expiring record cannot remove its hours.
    fn write_native_attempts(
        &self,
        upsert: &mut Statement<'_>,
        repo: &str,
        hour: i64,
        cutoff: i64,
    ) -> rusqlite::Result<BTreeMap<String, WriterTime>> {
        let mut hosts = BTreeMap::new();
        for run in self.writers().filter(|run| writer_record(run)) {
            let (Some(host), Some(id)) = (run["host"].as_str(), run["run_id"].as_str()) else {
                continue;
            };
            hosts.entry(host.to_owned()).or_default();
            let id = session_tag(id);
            for (start, end) in writer_intervals(run, cutoff) {
                let duration = overlap(start, end, hour, cutoff);
                if duration == 0 {
                    continue;
                }
                let mut time = WriterTime::default();
                if let Some(turns) = run["writer_turns"].as_array() {
                    let mut observed = false;
                    let active = turns
                        .iter()
                        .filter_map(|turn| {
                            let begin = seconds(&turn["started"])?;
                            if !(start..end).contains(&begin) {
                                return None;
                            }
                            observed = true;
                            let finish = seconds(&turn["ended"]).unwrap_or(cutoff).min(end);
                            Some(overlap(begin, finish, hour, cutoff))
                        })
                        .sum::<i64>();
                    if observed {
                        time.measured = duration;
                        time.active = active.min(duration);
                    }
                }
                upsert.execute(params![
                    repo,
                    hour,
                    host,
                    id,
                    start,
                    duration,
                    time.measured,
                    time.active
                ])?;
            }
        }
        Ok(hosts)
    }
}

/// Project native timing and uncovered harness spans onto each observed hour.
fn write_writer_hours(
    db: &Connection,
    repo: &str,
    inputs: &Inputs,
    hours: BTreeSet<i64>,
) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS throughput_harness_hourly(
            repo TEXT NOT NULL COLLATE NOCASE,bucket INTEGER NOT NULL,host TEXT NOT NULL,
            running INTEGER NOT NULL,PRIMARY KEY(repo,bucket,host))",
    )?;
    let mut old = db.prepare(
        "SELECT w.host,w.running,w.measured,w.active,coalesce(h.running,0)
         FROM throughput_writer_hourly w LEFT JOIN throughput_harness_hourly h
           ON h.repo=w.repo COLLATE NOCASE AND h.bucket=w.bucket AND h.host=w.host
         WHERE w.repo COLLATE NOCASE=?1 AND w.bucket=?2",
    )?;
    let mut native = db.prepare(
        "INSERT INTO throughput_native_writer_attempt_hourly VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT DO UPDATE SET running=excluded.running,
             measured=CASE WHEN excluded.measured>0 THEN excluded.measured ELSE min(measured,excluded.running) END,
             active=CASE WHEN excluded.measured>0 THEN excluded.active ELSE min(active,excluded.running) END",
    )?;
    let mut native_totals = db.prepare(
        "SELECT host,sum(running),sum(measured),sum(active) FROM throughput_native_writer_attempt_hourly
         WHERE repo=?1 AND bucket=?2 GROUP BY host",
    )?;
    let mut sessions = db.prepare(
        "SELECT host,summary->>'role',summary->>'started',
                coalesce(summary->>'ended',summary->>'last') AS stopped,
                coalesce(summary->'$.projection.pauses','[]')
         FROM throughput_harness_session
         WHERE repo=?1 AND day>=?4 AND NOT coalesce(summary->>'$.projection.native_time',0)
           AND summary->>'started'<?3 AND stopped>?2",
    )?;
    let mut writer = db.prepare(
        "INSERT INTO throughput_writer_hourly VALUES(?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT DO UPDATE SET through=excluded.through,running=excluded.running,
         measured=excluded.measured,active=excluded.active
         WHERE excluded.through>=throughput_writer_hourly.through",
    )?;
    let mut watermarks = db.prepare(
        "SELECT through FROM throughput_hourly WHERE repo COLLATE NOCASE=?1 AND bucket=?2",
    )?;
    for bucket in hours {
        let through = watermarks.query_row(params![repo, bucket], |row| row.get::<_, i64>(0))?;
        let prior_native = native_times(&mut native_totals, repo, bucket)?;
        let mut hosts = inputs.write_native_attempts(&mut native, repo, bucket, through)?;
        hosts.extend(native_times(&mut native_totals, repo, bucket)?);
        let mut harness = BTreeMap::<String, i64>::new();
        let mut observed = sessions.query(params![
            repo,
            bucket,
            through,
            bucket.div_euclid(pg_worker_core::resource_history::DAY)
                * pg_worker_core::resource_history::DAY
        ])?;
        while let Some(row) = observed.next()? {
            let role: Option<String> = row.get(1)?;
            if role
                .as_deref()
                .is_some_and(pg_worker_core::resource_history::harness::writer_role)
            {
                let start: i64 = row.get(2)?;
                let stop: i64 = row.get(3)?;
                let pauses: Vec<[i64; 2]> = serde_json::from_str(&row.get::<_, String>(4)?)
                    .map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            4,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?;
                let paused: i64 = pauses
                    .into_iter()
                    .map(|[from, until]| overlap(start.max(from), stop.min(until), bucket, through))
                    .sum();
                let running = overlap(start, stop, bucket, through) - paused;
                if running > 0 {
                    *harness.entry(row.get(0)?).or_default() += running;
                }
            }
        }
        let mut retire = Vec::new();
        let mut previous = old.query(params![repo, bucket])?;
        while let Some(row) = previous.next()? {
            let host: String = row.get(0)?;
            let previous_harness: i64 = row.get(4)?;
            let baseline = WriterTime {
                running: (row.get::<_, i64>(1)? - previous_harness).max(0),
                measured: row.get(2)?,
                active: row.get(3)?,
            };
            let keyed = prior_native.get(&host);
            // A legacy subtotal can overlap the keyed measurements. Treat it as a floor
            // only while it exceeds the evidence already stored under attempt identities.
            let floor = if keyed.is_none_or(|time| {
                baseline.running > time.running
                    || baseline.measured > time.measured
                    || baseline.active > time.active
            }) {
                baseline
            } else {
                WriterTime::default()
            };
            if let Some(time) = hosts.get_mut(&host) {
                time.running = time.running.max(floor.running);
                time.measured = time.measured.max(floor.measured);
                time.active = time.active.max(floor.active);
            } else if previous_harness == 0 || floor.running > 0 || harness.contains_key(&host) {
                hosts.insert(host, floor);
            } else {
                retire.push(host);
            }
        }
        drop(previous);
        for host in retire {
            db.execute(
                "DELETE FROM throughput_writer_hourly WHERE repo COLLATE NOCASE=?1 AND bucket=?2 AND host=?3",
                params![repo,bucket,host],
            )?;
        }
        for host in harness.keys() {
            hosts.entry(host.clone()).or_default();
        }
        for (host, time) in hosts {
            writer.execute(params![
                repo,
                bucket,
                through,
                host,
                time.running + harness.get(&host).copied().unwrap_or(0),
                time.measured,
                time.active
            ])?;
        }
        db.execute(
            "DELETE FROM throughput_harness_hourly WHERE repo=?1 AND bucket=?2",
            params![repo, bucket],
        )?;
        for (host, seconds) in harness {
            db.execute(
                "INSERT INTO throughput_harness_hourly VALUES(?1,?2,?3,?4)",
                params![repo, bucket, host, seconds],
            )?;
        }
    }
    Ok(())
}

/// Sum retained native attempts per host for one measured hour.
fn native_times(
    query: &mut Statement<'_>,
    repo: &str,
    bucket: i64,
) -> rusqlite::Result<BTreeMap<String, WriterTime>> {
    query
        .query_map(params![repo, bucket], |row| {
            Ok((
                row.get(0)?,
                WriterTime {
                    running: row.get(1)?,
                    measured: row.get(2)?,
                    active: row.get(3)?,
                },
            ))
        })?
        .collect()
}
