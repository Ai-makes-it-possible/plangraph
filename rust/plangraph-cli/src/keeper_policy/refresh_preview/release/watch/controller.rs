//! Keep the scheduled watch pending until the controller has authoritative landing inputs.
use super::*;
use crate::{
    ci_watch::github::repository,
    keeper_policy::refresh_preview::{Result, Session},
    land::git,
};
use pg_worker_core::{
    hosts::HostRegistry,
    run::{chain_record::Step, record::valid_run_id, record_file, review_signal::is_origin_copy},
};
use std::{
    fs,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

static RUNS: Mutex<Option<(PathBuf, fs::ReadDir)>> = Mutex::new(None);

/// Reuse the applying pass's host observations under an independent watch budget.
pub(in crate::keeper_policy::refresh_preview) fn tick(session: &Session<'_>) {
    if let Err(reason) = advance(session) {
        eprintln!(
            "{}",
            json!({"event":"install_watch_pending","reason":reason})
        );
    }
}

/// Visit a bounded page of local runs, including ones whose queue receipt disappeared.
fn advance(session: &Session<'_>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let Some(path) = std::env::var_os("PG_LANDING_HOSTS").filter(|path| !path.is_empty()) else {
        return Ok(());
    };
    let registry =
        HostRegistry::load(Path::new(&path)).map_err(|_| "landing registry unavailable")?;
    let owner = registry.self_host();
    if !owner.orchestration_only
        || registry
            .hosts
            .iter()
            .filter(|h| h.orchestration_only)
            .count()
            != 1
    {
        return Ok(());
    }
    let state = Path::new(&owner.state_dir);
    let Ok(mut scan) = RUNS.try_lock() else {
        return Ok(());
    };
    if scan.as_ref().is_none_or(|(path, _)| path != state) {
        if !state.join("runs").exists() {
            return Ok(());
        }
        *scan = Some((
            state.into(),
            fs::read_dir(state.join("runs")).map_err(|e| e.to_string())?,
        ));
    }
    let py = session.py;
    let releases: Coverage = session
        .refresh
        .attr("_bundle")?
        .method("get", &[&py.text("_release_coverage")?, &py.dict()?])?
        .decode_json()?;
    py.native(|| {
        let Some(repo) = owner.repos.get("plangraph") else {
            return;
        };
        let mut command = git::command(Path::new(&repo.root), None);
        let slug = pg_worker_core::host_command::capture_with_environment_until(
            command.args(["remote", "get-url", &repo.remote]),
            deadline,
        )
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| repository(&String::from_utf8_lossy(&output.stdout)).ok());
        for _ in (0..32).take_while(|_| Instant::now() < deadline) {
            let Some(entry) = scan.as_mut().and_then(|(_, rows)| rows.next()) else {
                *scan = None;
                break;
            };
            let Ok(entry) = entry else {
                continue;
            };
            let Ok(run) = entry.file_name().into_string() else {
                continue;
            };
            if !valid_run_id(&run) || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            if !record_file::read_json(&entry.path().join("record.json"))
                .is_ok_and(|row| is_origin_copy(&row))
            {
                continue;
            }
            let queue = chain_record::owned(state, &run, true)
                .remove(LandingQueue::FILE)
                .and_then(|row| serde_json::from_value::<Receipt<LandingQueue>>(row).ok());
            if queue
                .as_ref()
                .is_none_or(|row| row.common.state != "merged")
                && !entry.path().join("chain").join(Install::FILE).exists()
            {
                continue;
            }
            let previous = chain_record::read::<Install>(state, &run).ok().flatten();
            let common = queue
                .as_ref()
                .map(|row| &row.common)
                .or_else(|| previous.as_ref().map(|row| &row.common));
            if !common
                .zip(slug.as_deref())
                .is_some_and(|(row, slug)| row.repository.eq_ignore_ascii_case(slug))
            {
                continue;
            }
            // Stage 2d supplies the authority that binds the write, PR and merge result.
            let scope = Err("authoritative merged writer/head/PR/run result unavailable".into());
            let (status, reason) =
                match observe(state, &run, queue.as_ref(), scope, &releases, Utc::now()) {
                    Ok(Some(row)) => (row.common.state, row.common.reason),
                    Err(reason) => ("pending".into(), Some(reason)),
                    Ok(None) => continue,
                };
            eprintln!(
                "{}",
                json!({"event":"install_watch","run":run,"state":status,"reason":reason})
            );
        }
    });
    Ok(())
}
