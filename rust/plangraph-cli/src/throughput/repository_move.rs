//! Move the verified former repository's keys without losing destination rows.
use super::database::{database_error, Db};
use crate::ci_watch::github::same_repository;
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use serde_json::{json, Map, Value};
use std::path::Path;

#[path = "page_session_move.rs"]
mod session_move;
#[cfg(unix)]
pub(in crate::throughput) use session_move::{keyed_replacements, session_replacements};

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

    let columns = key_suffix(&other_keys(db, table)?);
    consolidate(
        db,
        table,
        &columns,
        preservation_order(table).unwrap_or("rowid DESC"),
        None,
    )?;
    let table = identifier(table);
    let index = identifier(&index);
    db.execute_batch(&format!(
        "CREATE UNIQUE INDEX {index} ON {table}(repo COLLATE NOCASE{columns})"
    ))?;
    Ok(true)
}

/// Preserve immutable evidence, completed coverage, and the freshest stored diagnostics.
fn preservation_order(table: &str) -> Option<&'static str> {
    Some(match table {
        "throughput_source" => "checked DESC, rowid DESC",
        "throughput_hourly" | "throughput_writer_hourly" | "throughput_quota_window" => {
            "through DESC, rowid DESC"
        }
        "throughput_item_landing" => "landed, rowid",
        "throughput_landing_lookup_attempt" => "attempted DESC, rowid DESC",
        "throughput_landing_membership_gap" => {
            "(reason='membership_conflict') DESC, observed_at DESC, rowid DESC"
        }
        "throughput_landing_membership" | "throughput_pr_time" | "throughput_quota_sample" => {
            "rowid"
        }
        _ => return None,
    })
}

/// Extend a repository identity with its remaining quoted key columns.
fn key_suffix(keys: &[String]) -> String {
    keys.iter()
        .map(|key| format!(",{}", identifier(key)))
        .collect()
}

/// Resolve legacy case variants before indexing or rewriting their keys.
fn consolidate(
    db: &Connection,
    table: &str,
    columns: &str,
    order: &str,
    repo: Option<&str>,
) -> rusqlite::Result<usize> {
    if table == "throughput_quota_sample" {
        super::subscriptions::merge_case_variants(db, columns, repo)?;
    }
    let table = identifier(table);
    db.execute(
        &format!(
            "DELETE FROM {table} WHERE rowid IN (
            SELECT rowid FROM (
                SELECT rowid, row_number() OVER (
                    PARTITION BY repo COLLATE NOCASE{columns} ORDER BY {order}
                ) AS duplicate FROM {table}
                WHERE ?1 IS NULL OR repo COLLATE NOCASE=?1
            ) WHERE duplicate > 1
        )"
        ),
        [repo],
    )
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
    // including committed WAL pages. Sync the backup before changing any key and
    // keep its cleanup guard until the move commits.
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
    #[cfg(unix)]
    std::fs::File::open(parent)
        .and_then(|dir| dir.sync_all())
        .map_err(|error| format!("cannot sync telemetry backup directory: {error}"))?;
    let counts = move_rows(&transaction, pending, old, new)?;
    transaction.commit().map_err(database_error)?;
    let (_, backup_path) = backup
        .keep()
        .map_err(|error| format!("cannot keep telemetry backup: {error}"))?;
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

#[cfg(test)]
mod tests;

type MoveTable = (String, String, Vec<String>);

/// Rewrite keys inside the caller's transaction and rebuild derived harness totals.
fn move_rows(
    db: &Connection,
    mut pending: Vec<MoveTable>,
    old: &str,
    new: &str,
) -> Result<Map<String, Value>, String> {
    let mut counts = Map::new();
    let lower = new.to_ascii_lowercase();
    let sessions = pending
        .iter()
        .any(|(table, _, _)| table.starts_with("throughput_harness_"));
    let producer_rollup = sessions && session_move::producer_rollup(db).map_err(database_error)?;
    if sessions {
        session_move::prune_part_collisions(db, old, new).map_err(database_error)?;
    }
    pending.sort_by_key(|(table, _, _)| {
        matches!(table.as_str(), session_move::ACCEPT | session_move::LEGACY)
    });
    for (table, quoted, keys) in pending {
        if producer_rollup && table == "throughput_harness_daily" {
            continue;
        }
        let new = if table == "landing" { &lower } else { new };
        let mut collisions = match table.as_str() {
            "throughput_harness_session" => session_move::merge_sessions(db, old, new),
            session_move::ACCEPT => session_move::reconcile_charges(db, old, new).map(|()| 0),
            session_move::LEGACY => session_move::reconcile_legacy(db, old, new).map(|()| 0),
            _ => Ok(0),
        }
        .map_err(database_error)?;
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
        collisions += db
            .execute(&remove_collisions, [old, new])
            .map_err(database_error)?;
        if let Some(order) = preservation_order(&table) {
            collisions += consolidate(db, &table, &key_suffix(&keys), order, Some(old))
                .map_err(database_error)?;
        }
        if table == "throughput_landing_membership" {
            super::landings::move_envelopes(db, old, new)?;
        }
        let moved = db
            .execute(
                &format!("UPDATE OR IGNORE {quoted} SET repo=?2 WHERE repo COLLATE NOCASE=?1"),
                [old, new],
            )
            .map_err(database_error)?;
        // Case variants may collide with one another when they acquire the new spelling.
        collisions += db
            .execute(&remove_collisions, [old, new])
            .map_err(database_error)?;
        if db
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
    if producer_rollup {
        db.execute(
            "DELETE FROM throughput_harness_daily WHERE repo COLLATE NOCASE=?1",
            [old],
        )
        .map_err(database_error)?;
    } else if sessions {
        session_move::rebuild_legacy_totals(db, new).map_err(database_error)?;
    }
    Ok(counts)
}
