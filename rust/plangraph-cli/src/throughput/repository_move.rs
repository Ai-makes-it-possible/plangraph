//! Move the verified former repository's keys without losing destination rows.
use super::database::{database_error, Db};
use crate::ci_watch::github::same_repository;
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(crate) const FORMER: &str = "PLANGRAPH_THROUGHPUT_FORMER_REPO";

/// Quote SQLite identifiers discovered from the database schema.
fn identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// List every table whose primary key includes the repository, including legacy tables.
fn tables(db: &Connection) -> rusqlite::Result<Vec<(String, Vec<String>)>> {
    let mut statement = db.prepare(
        "SELECT m.name FROM sqlite_schema m WHERE m.type='table' AND EXISTS(
             SELECT 1 FROM pragma_table_info(m.name) WHERE name='repo' AND pk > 0
         ) ORDER BY m.name",
    )?;
    let names = statement.query_map([], |row| row.get::<_, String>(0))?;
    names
        .map(|name| {
            let name = name?;
            let keys = other_keys(db, &name)?;
            Ok((name, keys))
        })
        .collect()
}

/// Retain the non-repository columns of a logical primary key.
fn other_keys(db: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut keys = db.prepare(
        "SELECT name FROM pragma_table_info(?1) WHERE pk > 0 AND name != 'repo' ORDER BY pk",
    )?;
    let rows = keys.query_map([table], |row| row.get::<_, String>(0))?;
    rows.collect()
}

/// Enforce GitHub identity for collector-owned keys while retaining the surviving spelling.
/// Call inside the writer transaction, after creating the table and before preparing upserts.
pub(in crate::throughput) fn index_keys(db: &Connection, table: &str) -> rusqlite::Result<bool> {
    let index = format!("{table}_github_key");
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='index' AND name=?1)",
        [&index],
        |row| row.get(0),
    )?;
    if exists {
        return Ok(false);
    }

    // Preserve immutable evidence, known coverage, and the freshest stored diagnostics.
    let order = match table {
        "throughput_source" => "checked DESC, rowid DESC",
        "throughput_hourly" => "through DESC, rowid DESC",
        "throughput_item_landing" => "landed, rowid",
        "throughput_landing_lookup_attempt" => "attempted DESC, rowid DESC",
        "throughput_landing_membership_gap" => {
            "(reason='membership_conflict') DESC, observed_at DESC, rowid DESC"
        }
        "throughput_landing_membership" | "throughput_pr_time" | "throughput_quota_sample" => {
            "rowid"
        }
        _ => "rowid DESC",
    };
    let columns = other_keys(db, table)?
        .iter()
        .map(|key| format!(",{}", identifier(key)))
        .collect::<String>();
    let table = identifier(table);
    let index = identifier(&index);
    db.execute_batch(&format!(
        "DELETE FROM {table} WHERE rowid IN (
            SELECT rowid FROM (
                SELECT rowid, row_number() OVER (
                    PARTITION BY repo COLLATE NOCASE{columns} ORDER BY {order}
                ) AS duplicate FROM {table}
            ) WHERE duplicate > 1
        );
        CREATE UNIQUE INDEX {index} ON {table}(repo COLLATE NOCASE{columns});"
    ))?;
    Ok(true)
}

/// Move only keys supported by a fresh forge redirect, before the tick reads its watermark.
pub(super) fn run(db: &Db, old: &str, new: &str) -> Result<Value, String> {
    if same_repository(old, new) {
        return Ok(Value::Null);
    }
    let mut connection = db.open(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(database_error)?;
    let mut pending = Vec::new();
    for (table, keys) in tables(&transaction).map_err(database_error)? {
        let quoted = identifier(&table);
        if transaction
            .query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {quoted} WHERE repo COLLATE NOCASE=?1)"),
                [old],
                |row| row.get::<_, bool>(0),
            )
            .map_err(database_error)?
        {
            pending.push((table, quoted, keys));
        }
    }
    if pending.is_empty() {
        return Ok(Value::Null);
    }
    if !crate::keeper_policy::merged_pr_batch::redirect(Path::new("gh"), old, new) {
        return Err(
            "former repository does not have a verified redirect to the collector repository"
                .into(),
        );
    }

    // The write reservation blocks other writers while VACUUM copies the committed snapshot,
    // including committed WAL pages. Publish the backup before changing any key.
    let parent =
        db.0.parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
    let backup = tempfile::Builder::new()
        .prefix("landing-before-repository-move-")
        .suffix(".sqlite3")
        .tempfile_in(parent)
        .map_err(|error| format!("cannot stage telemetry backup: {error}"))?;
    db.open(OpenFlags::SQLITE_OPEN_READ_ONLY)?
        .execute(
            "VACUUM main INTO ?1",
            [backup.path().to_str().ok_or("backup path is not UTF-8")?],
        )
        .map_err(database_error)?;
    backup
        .as_file()
        .sync_all()
        .map_err(|error| format!("cannot sync telemetry backup: {error}"))?;
    let (_, backup_path) = backup
        .keep()
        .map_err(|error| format!("cannot keep telemetry backup: {error}"))?;
    #[cfg(unix)]
    std::fs::File::open(parent)
        .and_then(|dir| dir.sync_all())
        .map_err(|error| format!("cannot sync telemetry backup directory: {error}"))?;
    let mut counts = Map::new();
    let lower = new.to_ascii_lowercase();
    for (table, quoted, keys) in pending {
        let new = if table == "landing" { &lower } else { new };
        let equal = keys
            .iter()
            .map(|key| {
                let key = identifier(key);
                format!(" AND target.{key} IS source.{key}")
            })
            .collect::<String>();
        let remove_collisions = format!(
            "DELETE FROM {quoted} AS source WHERE repo COLLATE NOCASE=?1 AND EXISTS(
                SELECT 1 FROM {quoted} AS target WHERE target.repo COLLATE NOCASE=?2{equal})"
        );
        let mut collisions = transaction
            .execute(&remove_collisions, [old, new])
            .map_err(database_error)?;
        if table == "throughput_landing_membership" {
            move_envelopes(&transaction, old, new)?;
        }
        let moved = transaction
            .execute(
                &format!("UPDATE OR IGNORE {quoted} SET repo=?2 WHERE repo COLLATE NOCASE=?1"),
                [old, new],
            )
            .map_err(database_error)?;
        // Case variants may collide with one another when they acquire the new spelling.
        collisions += transaction
            .execute(&remove_collisions, [old, new])
            .map_err(database_error)?;
        if transaction
            .query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {quoted} WHERE repo COLLATE NOCASE=?1)"),
                [old],
                |row| row.get::<_, bool>(0),
            )
            .map_err(database_error)?
        {
            return Err(format!("could not move former repository rows in {table}"));
        }
        counts.insert(table, json!({"moved":moved,"collisions":collisions}));
    }
    transaction.commit().map_err(database_error)?;
    Ok(json!({"from":old,"to":new,"backup":backup_path,"tables":counts}))
}

/// Read nonempty former names from the operator's comma-separated settings.
pub(crate) fn former_names(names: &str) -> impl Iterator<Item = &str> {
    names
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

/// Follow a publisher's former repository name once its collector watermark has moved.
pub(crate) fn published_repo<'a>(
    db: &Connection,
    env: &'a super::Env,
    repo: &'a str,
) -> rusqlite::Result<&'a str> {
    if let Some(new) = env.get("PLANGRAPH_THROUGHPUT_REPO") {
        if env
            .get(FORMER)
            .is_some_and(|names| former_names(names).any(|name| same_repository(name, repo)))
            && Db::observed_through(db, new)?.is_some()
        {
            return Ok(new);
        }
    }
    Ok(repo)
}

/// Keep envelope identity and digest consistent with the new key; the backup retains the originals.
fn move_envelopes(db: &Connection, old: &str, new: &str) -> Result<(), String> {
    let mut read = db
        .prepare("SELECT repo,landed_sha,envelope FROM throughput_landing_membership WHERE repo COLLATE NOCASE=?1")
        .map_err(database_error)?;
    let rows = read
        .query_map([old], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(database_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(database_error)?;
    let mut update = db.prepare(
        "UPDATE throughput_landing_membership SET envelope=?3,digest=?4 WHERE repo COLLATE NOCASE=?1 AND landed_sha=?2 AND envelope=?5",
    ).map_err(database_error)?;
    for (stored_repo, sha, before) in rows {
        let mut envelope: Value = serde_json::from_str(&before)
            .map_err(|_| "cannot migrate an invalid landing membership envelope")?;
        if !envelope["repo"]
            .as_str()
            .is_some_and(|name| same_repository(name, &stored_repo))
        {
            return Err("cannot migrate landing membership with an inconsistent repository".into());
        }
        envelope["repo"] = json!(new);
        let bytes = super::landings::canonical(&envelope);
        let digest = format!("{:x}", Sha256::digest(bytes.as_bytes()));
        update
            .execute(rusqlite::params![stored_repo, sha, bytes, digest, before])
            .map_err(database_error)?;
    }
    Ok(())
}
