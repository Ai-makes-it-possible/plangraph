//! Apply repository continuity and refresh configured inputs before an hourly collection.
use super::{
    collect, database::Db, repository_move, subscriptions, timestamp, Env, BASELINE_START, HOUR,
};
use chrono::Utc;
use serde_json::{json, Value};
use std::{fs, io, path::Path, time::Duration};

const JOURNAL_MAX_AGE: Duration = Duration::from_secs(3600);

/// Run the installed collector against the selected repository and its current source data.
pub(super) fn run(
    home: &Path,
    db: &Db,
    env: &Env,
    repo: &str,
    project: &str,
    reference: &str,
    keeper: &Path,
) -> Result<Value, String> {
    // A candidate may arm this timer before its rollout has passed readback.
    let journal = crate::host_sync::release::state_path(home).join("rollout-restore.json");
    match fs::metadata(&journal) {
        Ok(metadata) => {
            if metadata
                .modified()
                .map_err(|error| error.to_string())?
                .elapsed()
                .is_ok_and(|age| age >= JOURNAL_MAX_AGE)
            {
                return Err("release rollback journal remains active after one hour".into());
            }
            return Ok(json!({"deferred":"release rollback journal is active"}));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    if !crate::host_sync::unit_env::telemetry::collector_repository_current(home, env, repo)? {
        return Err("collector repository settings changed before this tick".into());
    }
    let end = Utc::now().timestamp().div_euclid(HOUR) * HOUR;
    db.check_landing()?;
    let mut migrations = Vec::new();
    for old in env
        .get(repository_move::FORMER)
        .into_iter()
        .flat_map(|names| repository_move::former_names(names))
    {
        let migration = repository_move::run(db, old, repo)?;
        if !migration.is_null() {
            eprintln!("throughput repository move: {migration}");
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
