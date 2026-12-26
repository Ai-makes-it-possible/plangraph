//! Apply repository continuity and refresh configured inputs before an hourly collection.
use super::{
    collect, database::Db, repository_move, subscriptions, timestamp, Env, BASELINE_START, HOUR,
};
use chrono::Utc;
use serde_json::{json, Value};
use std::path::Path;

/// Run the installed collector against the selected repository and its current source data.
pub(super) fn run(
    db: &Db,
    env: &Env,
    repo: &str,
    project: &str,
    reference: &str,
    keeper: &Path,
) -> Result<Value, String> {
    let end = Utc::now().timestamp().div_euclid(HOUR) * HOUR;
    db.check_landing()?;
    let mut migrations = Vec::new();
    for old in env
        .get(repository_move::FORMER)
        .into_iter()
        .flat_map(|names| names.split(','))
        .filter(|name| !name.is_empty())
    {
        let migration = repository_move::run(db, old, repo)?;
        if !migration.is_null() {
            migrations.push(migration);
        }
    }
    let configured = timestamp(
        env.get("PLANGRAPH_THROUGHPUT_START")
            .map_or(BASELINE_START, String::as_str),
    )?;
    let start = db
        .through(repo)?
        .map(|through| (through.div_euclid(HOUR) * HOUR).min(end - 2 * HOUR))
        .unwrap_or(configured);
    let end = end.min(start.saturating_add(31 * 24 * HOUR));

    let export_error = if env.contains_key("QUOTA_SNAPSHOT_DB") {
        subscriptions::export(env, Path::new(".")).err()
    } else {
        None
    };
    let mut result = collect(
        db,
        env,
        repo,
        project,
        reference,
        keeper,
        (start..end, export_error.is_some()),
    )?;
    if !migrations.is_empty() {
        result["repository_moves"] = json!(migrations);
    }
    if let Some(error) = export_error {
        result["quota_export_error"] = json!(error);
    }
    Ok(result)
}
