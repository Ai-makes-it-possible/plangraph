//! Persist retry rotation independently of the gap schema used by earlier collectors.
use super::super::database::{database_error, query, table_exists};
use rusqlite::{params, Connection};

/// Retry the least recently attempted gaps before current arrivals.
pub(in crate::throughput) fn pending(db: &Connection, repo: &str) -> Result<Vec<String>, String> {
    if !table_exists(db, "throughput_landing_membership_gap").map_err(database_error)? {
        return Ok(Vec::new());
    }
    let tracked = table_exists(db, "throughput_landing_lookup_attempt").map_err(database_error)?;
    let (join, order) = if tracked {
        ("LEFT JOIN throughput_landing_lookup_attempt a ON a.repo COLLATE NOCASE=g.repo AND a.landed_sha=g.landed_sha", "MIN(a.attempted),")
    } else {
        ("", "")
    };
    let rows = query(
        db,
        &format!(
            "SELECT g.landed_sha FROM throughput_landing_membership_gap g {join}
         WHERE g.repo COLLATE NOCASE=?1 AND g.reason='queue_association_unavailable'
         GROUP BY g.landed_sha ORDER BY {order} MIN(g.observed_at), g.landed_sha LIMIT 100"
        ),
        repo,
    )?;
    Ok(rows
        .iter()
        .filter_map(|row| row["landed_sha"].as_str().map(str::to_owned))
        .collect())
}

/// Keep the four-column gap contract while retaining timestamps from staged upgrades.
pub(super) fn ensure_schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS throughput_landing_lookup_attempt(
    repo TEXT NOT NULL, landed_sha TEXT NOT NULL, attempted INTEGER NOT NULL,
    PRIMARY KEY(repo,landed_sha)
);
",
    )?;
    if db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('throughput_landing_membership_gap') WHERE name='attempted')", [], |row| row.get::<_, bool>(0))? {
        db.execute_batch("INSERT OR IGNORE INTO throughput_landing_lookup_attempt
            SELECT repo,landed_sha,attempted FROM throughput_landing_membership_gap WHERE attempted IS NOT NULL;
            ALTER TABLE throughput_landing_membership_gap DROP COLUMN attempted;")?;
    }
    super::super::repository_move::index_keys(db, "throughput_landing_lookup_attempt").map(|_| ())
}

/// Record selected gaps even when their Git objects could not be read.
pub(super) fn record<'a>(
    db: &Connection,
    repo: &str,
    selected: impl Iterator<Item = &'a String>,
) -> rusqlite::Result<()> {
    let mut forget = db.prepare(
        "DELETE FROM throughput_landing_lookup_attempt WHERE repo COLLATE NOCASE=?1 AND landed_sha=?2",
    )?;
    let mut attempt = db.prepare(
        "INSERT INTO throughput_landing_lookup_attempt
         SELECT repo,landed_sha,unixepoch() FROM throughput_landing_membership_gap
         WHERE repo COLLATE NOCASE=?1 AND landed_sha=?2 AND reason='queue_association_unavailable'",
    )?;
    for sha in selected {
        forget.execute(params![repo, sha])?;
        attempt.execute(params![repo, sha])?;
    }
    Ok(())
}
