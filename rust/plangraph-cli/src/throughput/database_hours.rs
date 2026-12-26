//! Hourly rows of one collection, and the hours that have no item count yet.
use super::{
    database::{database_error, query, table_exists, Db},
    runs::Inputs,
    Hour, HOUR,
};
use rusqlite::{params, Connection, OpenFlags};
use std::collections::BTreeMap;

impl Db {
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

    pub(super) fn write_hours(
        connection: &Connection,
        repo: &str,
        end: i64,
        hours: &BTreeMap<i64, Hour>,
        inputs: &Inputs,
        items_known: bool,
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
            ON CONFLICT(repo,bucket) DO UPDATE SET through=excluded.through, commits=excluded.commits,
            items_closed=CASE WHEN ?6 THEN excluded.items_closed ELSE throughput_hourly.items_closed END
            WHERE excluded.through >= throughput_hourly.through")?;
        let mut writer = connection.prepare("INSERT INTO throughput_writer_hourly VALUES(?1,?2,?3,?4,?5,?6,?7)
            ON CONFLICT(repo,bucket,host) DO UPDATE SET through=excluded.through,running=excluded.running,
            measured=excluded.measured,active=excluded.active WHERE excluded.through >= throughput_writer_hourly.through")?;
        let mut quota = connection.prepare(
            "INSERT INTO throughput_quota_window VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
            ON CONFLICT(repo,bucket,provider,account,window) DO UPDATE SET through=excluded.through,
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
            for (host, time) in inputs.writer_time(bucket, through) {
                writer.execute(params![
                    repo,
                    bucket,
                    through,
                    host,
                    time.running,
                    time.measured,
                    time.active
                ])?;
            }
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
        Ok(())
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
