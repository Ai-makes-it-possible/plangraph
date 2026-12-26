//! The collector's quota publication and original observations.
use super::{
    database::{database_error, query, table_exists},
    Env,
};
use crate::feeder::{quota, quota_export_history};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{ops::Range, path::Path};

const SOURCE_KIND: &str = "snapshot_db";
const SCHEMA_VERSION: u64 = 1;
const NS: i64 = 1_000_000_000;

/// Attribute no campaign consumption while the owner attestation is unavailable.
pub(super) fn comparison_scope() -> Value {
    json!({
        "scope":"account-level estimate only",
        "campaign_percentage_points_per_item":null,
        "reason":"quota_attestation_unavailable",
    })
}

/// Decode UTC instants that fit in SQLite's signed integer nanosecond column.
fn instant(value: &Value) -> Option<i64> {
    i64::try_from(quota::stamp_ns(value)?)
        .ok()
        .filter(|at| *at >= 0)
}

/// Publish the configured snapshot database through the feeder's read-only history adapter.
pub(super) fn export(env: &Env, checkout: &Path) -> Result<Value, String> {
    let repo = checkout
        .canonicalize()
        .ok()
        .filter(|path| {
            path.join("src/plangraph/routing_support/quota_snapshots.py")
                .is_file()
        })
        .ok_or("export-quota requires a plangraph checkout")?;
    let configured = |key| {
        env.get(key)
            .filter(|path| !path.is_empty())
            .map(Path::new)
            .ok_or_else(|| format!("{key} required"))
    };
    let source = repo
        .join(configured("QUOTA_SNAPSHOT_DB")?)
        .canonicalize()
        .ok()
        .filter(|path| path.is_file())
        .ok_or("quota snapshot database unavailable")?;
    let destination = configured("PLANGRAPH_THROUGHPUT_QUOTA")?;
    if same_file(&source, destination) {
        return Err("quota export destination resolves to the source database".into());
    }
    let mut env = env.clone();
    let path = source.to_str().ok_or("quota snapshot path is not UTF-8")?;
    env.insert("QUOTA_SNAPSHOT_DB".into(), path.into());
    let mut payload = quota_export_history(&env, &repo)?;
    let rows = payload
        .as_array_mut()
        .ok_or("quota history must be an array")?;
    let source_id = format!("{:x}", Sha256::digest(path.as_bytes()));
    let mut instants = rows
        .iter()
        .filter_map(|row| quota::observed(row).and_then(instant));
    let span = instants.next().map(|first| {
        instants.fold((first, first), |(start, end), at| {
            (start.min(at), end.max(at))
        })
    });
    for row in rows.iter_mut() {
        let fields = row
            .as_object_mut()
            .ok_or("quota history rows must be objects")?;
        fields.insert("source_kind".into(), json!(SOURCE_KIND));
        fields.insert("source_id".into(), json!(source_id));
        fields.insert("schema_version".into(), json!(SCHEMA_VERSION));
        fields.insert(
            "publication_first_ns".into(),
            json!(span.map(|(first, _)| first)),
        );
        fields.insert(
            "publication_last_ns".into(),
            json!(span.map(|(_, last)| last)),
        );
    }
    let count = rows.len();
    let bytes = format!("{payload}\n");
    pg_worker_core::run::record_io::atomic_write_private(destination, bytes.as_bytes())
        .map_err(|error| format!("cannot publish quota history: {error}"))?;
    Ok(json!({"rows":count}))
}

/// Refuse source aliases, including hard links on Unix.
fn same_file(source: &Path, destination: &Path) -> bool {
    if destination.canonicalize().is_ok_and(|path| path == source) {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Ok(b)) = (std::fs::metadata(source), std::fs::metadata(destination)) {
            return (a.dev(), a.ino()) == (b.dev(), b.ino());
        }
    }
    false
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS throughput_quota_sample (
    repo TEXT NOT NULL, provider TEXT NOT NULL, account TEXT NOT NULL, window TEXT NOT NULL,
    observed_ns INTEGER NOT NULL, reset_ns INTEGER NOT NULL, remaining_percent REAL, exhausted INTEGER,
    source_kind TEXT NOT NULL, source_id TEXT NOT NULL, schema_version INTEGER NOT NULL,
    publication_first_ns INTEGER, publication_last_ns INTEGER, conflicted INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(repo,provider,account,window,reset_ns,observed_ns,source_kind,source_id,schema_version)
);
CREATE INDEX IF NOT EXISTS throughput_quota_sample_github_time ON throughput_quota_sample(repo COLLATE NOCASE,observed_ns);
DROP INDEX IF EXISTS throughput_quota_sample_time;";

/// Combine publication bounds and detect conflicting legacy readings before dropping duplicates.
pub(super) fn merge_case_variants(
    db: &Connection,
    key_columns: &str,
    repo: Option<&str>,
) -> rusqlite::Result<()> {
    db.execute(
        &format!(
            "WITH compared AS (
                SELECT rowid, MIN(rowid) OVER identity AS keeper,
                    publication_first_ns, publication_last_ns,
                    conflicted OR remaining_percent IS NOT FIRST_VALUE(remaining_percent) OVER identity
                               OR exhausted IS NOT FIRST_VALUE(exhausted) OVER identity AS conflict
                FROM throughput_quota_sample
                WHERE ?1 IS NULL OR repo COLLATE NOCASE=?1
                WINDOW identity AS (PARTITION BY repo COLLATE NOCASE{key_columns} ORDER BY rowid)
            ), combined AS (
                SELECT keeper, MIN(publication_first_ns) AS first, MAX(publication_last_ns) AS last,
                    MAX(conflict) AS conflict FROM compared GROUP BY keeper HAVING COUNT(*) > 1
            )
            UPDATE throughput_quota_sample
            SET publication_first_ns=combined.first, publication_last_ns=combined.last, conflicted=combined.conflict
            FROM combined WHERE throughput_quota_sample.rowid=combined.keeper"
        ),
        [repo],
    )?;
    Ok(())
}

/// Retain original samples within the collector window. Repeat imports preserve first evidence.
pub(super) fn store(
    db: &Connection,
    repo: &str,
    window: Range<i64>,
    rows: &[Value],
) -> rusqlite::Result<()> {
    db.execute_batch(SCHEMA)?;
    super::repository_move::index_keys(db, "throughput_quota_sample")?;
    let mut insert = db.prepare("INSERT INTO throughput_quota_sample
        (repo,provider,account,window,observed_ns,reset_ns,remaining_percent,exhausted,
            source_kind,source_id,schema_version,publication_first_ns,publication_last_ns)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
        ON CONFLICT DO UPDATE SET
            publication_first_ns=COALESCE(MIN(throughput_quota_sample.publication_first_ns,excluded.publication_first_ns),
                throughput_quota_sample.publication_first_ns,excluded.publication_first_ns),
            publication_last_ns=COALESCE(MAX(throughput_quota_sample.publication_last_ns,excluded.publication_last_ns),
                throughput_quota_sample.publication_last_ns,excluded.publication_last_ns),
            conflicted=throughput_quota_sample.conflicted
                OR throughput_quota_sample.remaining_percent IS NOT excluded.remaining_percent
                OR throughput_quota_sample.exhausted IS NOT excluded.exhausted")?;
    for row in rows {
        let Some(at) = quota::observed(row)
            .and_then(instant)
            .filter(|at| window.contains(&(at / NS)))
        else {
            continue;
        };
        let Some((provider, account)) = quota::identity(row) else {
            continue;
        };
        let provider = provider.trim().to_ascii_lowercase();
        if provider.is_empty() {
            continue;
        }
        let reset =
            quota::field(row, &["next_reset_at", "nextResetAt", "resetAt"]).and_then(instant);
        insert.execute(params![
            repo,
            provider,
            account,
            quota::window(row).unwrap_or(""),
            at,
            reset.unwrap_or(-1),
            quota::observed_remaining_percent(row),
            quota::exhaustion(row),
            row["source_kind"].as_str().unwrap_or("unverified"),
            row["source_id"].as_str().unwrap_or(""),
            row["schema_version"].as_i64().unwrap_or(0),
            row["publication_first_ns"].as_i64(),
            row["publication_last_ns"].as_i64(),
        ])?;
    }
    Ok(())
}

/// Represent second-aligned and fractional observations in the same UTC format.
fn utc(ns: i64) -> Option<String> {
    (ns >= 0).then(|| {
        DateTime::<Utc>::from_timestamp_nanos(ns).to_rfc3339_opts(SecondsFormat::AutoSi, true)
    })
}

/// Return original quota observations, including an explicit reason for incomplete pair inputs.
pub(super) fn samples(db: &Connection, repo: &str) -> Result<Vec<Value>, String> {
    if !table_exists(db, "throughput_quota_sample").map_err(database_error)? {
        return Ok(Vec::new());
    }
    let mut rows = query(
        db,
        "SELECT provider,account,window,observed_ns,reset_ns,
        remaining_percent,exhausted,source_kind,source_id,schema_version,
        publication_first_ns,publication_last_ns,conflicted
        FROM throughput_quota_sample WHERE repo COLLATE NOCASE=?1
        ORDER BY observed_ns,provider,account,window,reset_ns,source_kind,source_id,schema_version",
        repo,
    )?;
    for row in &mut rows {
        row["observed_at"] = json!(row["observed_ns"].as_i64().and_then(utc));
        row["reset_at"] = json!(row["reset_ns"].as_i64().and_then(utc));
        row["exhausted"] = json!(row["exhausted"].as_i64().map(|v| v != 0));
        let reason = if row["conflicted"] == 1 {
            Some("observation_conflict")
        } else if row["account"] == "" {
            Some("account_unverified")
        } else if row["reset_at"].is_null() {
            Some("reset_unobserved")
        } else if row["window"] == "" {
            Some("window_unverified")
        } else if row["remaining_percent"].is_null() {
            Some("remaining_unobserved")
        } else if row["source_id"] == "" {
            Some("source_unverified")
        } else {
            None
        };
        row["unpaired_reason"] = json!(reason);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Upgrade quota keys while retaining the first observation and recording competing evidence.
    #[test]
    fn telemetry_quota_upgrade_consolidates_publications_and_drops_old_index() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute_batch(
            "DROP INDEX throughput_quota_sample_github_time;
             CREATE INDEX throughput_quota_sample_time ON throughput_quota_sample(repo,observed_ns);
             INSERT INTO throughput_quota_sample VALUES
                ('Fixture/Repo','fixture','account','weekly',20,100,80,0,'observed','source',1,11,21,0),
                ('fixture/repo','fixture','account','weekly',20,100,NULL,0,'observed','source',1,10,22,0),
                ('FIXTURE/REPO','fixture','account','weekly',20,100,80,0,'observed','source',1,12,23,0),
                ('Fixture/Repo','fixture','account','weekly',30,100,80,0,'observed','source',1,12,22,1),
                ('fixture/repo','fixture','account','weekly',30,100,80,0,'observed','source',1,13,23,0),
                ('Fixture/Repo','fixture','account','weekly',40,100,80,0,'observed','source',1,12,22,0),
                ('fixture/repo','fixture','account','weekly',40,100,80,0,'observed','source',1,13,23,0);",
        ).unwrap();
        let tx = db.transaction().unwrap();
        store(&tx, "Fixture/Repo", 0..1, &[]).unwrap();
        tx.commit().unwrap();
        let rows = samples(&db, "fixture/repo").unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["remaining_percent"], 80.0);
        assert_eq!(rows[0]["publication_first_ns"], 10);
        assert_eq!(rows[0]["publication_last_ns"], 23);
        assert_eq!(rows[0]["conflicted"], 1);
        assert_eq!(rows[1]["conflicted"], 1);
        assert_eq!(rows[2]["conflicted"], 0);
        assert!(!db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='throughput_quota_sample_time')",
            [],
            |row| row.get::<_, bool>(0)
        ).unwrap());
    }
}
