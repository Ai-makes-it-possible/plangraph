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
    collections::VecDeque,
    fs,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Watches {
    state: PathBuf,
    discovery: Option<fs::ReadDir>,
    active: VecDeque<String>,
}

static RUNS: Mutex<Option<Watches>> = Mutex::new(None);

/// Check controller-owned receipts under an independent watch budget.
pub(in crate::keeper_policy::refresh_preview) fn tick(session: &Session<'_>) {
    if let Err(reason) = session.py.native(poll) {
        eprintln!(
            "{}",
            json!({"event":"install_watch_pending","reason":reason})
        );
    }
}

/// The controller's receipt folder and repository slug; none on a computer that is not the only
/// orchestration host of the landing registry.
pub(in crate::keeper_policy::refresh_preview) fn controller_state(
    deadline: Instant,
) -> Result<Option<(PathBuf, String)>> {
    let Some(path) = std::env::var_os("PG_LANDING_HOSTS").filter(|path| !path.is_empty()) else {
        return Ok(None);
    };
    // No registry file: the controller was never set up on this computer.
    if matches!(fs::symlink_metadata(&path), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(None);
    }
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
        return Ok(None);
    }
    let Some(repo) = owner.repos.get("plangraph") else {
        return Ok(None);
    };
    let mut command = git::command(Path::new(&repo.root), None);
    let output = pg_worker_core::host_command::capture_with_environment_until(
        command.args(["remote", "get-url", &repo.remote]),
        deadline,
    )
    .ok()
    .filter(|output| output.status.success())
    .ok_or("landing repository unavailable")?;
    let slug = repository(&String::from_utf8_lossy(&output.stdout))
        .map_err(|_| "landing repository unavailable")?;
    Ok(Some((PathBuf::from(&owner.state_dir), slug)))
}

/// Sample known watches and retry failed saves before paging through retained runs.
fn poll() -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let Some((state, slug)) = controller_state(deadline)? else {
        return Ok(());
    };
    let (state, slug) = (state.as_path(), slug.as_str());
    let Ok(mut scan) = RUNS.try_lock() else {
        return Ok(());
    };
    let watches = scan.get_or_insert_with(Watches::default);
    if watches.state != state {
        *watches = Watches {
            state: state.into(),
            ..Watches::default()
        };
    }
    let mut sampled = BTreeSet::new();
    for _ in (0..watches.active.len()).take_while(|_| Instant::now() < deadline) {
        let run = watches.active.pop_front().expect("active watch");
        if visit(state, &run, slug) {
            watches.active.push_back(run.clone());
        }
        sampled.insert(run);
    }
    if watches.discovery.is_none() && Instant::now() < deadline {
        watches.discovery = match fs::read_dir(state.join("runs")) {
            Ok(rows) => Some(rows),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.to_string()),
        };
    }
    for _ in (0..32).take_while(|_| Instant::now() < deadline) {
        let Some(entry) = watches.discovery.as_mut().and_then(Iterator::next) else {
            watches.discovery = None;
            break;
        };
        if let Some(run) = entry
            .ok()
            .and_then(|entry| entry.file_name().into_string().ok())
        {
            if !sampled.contains(&run) && visit(state, &run, slug) {
                watches.active.push_back(run);
            }
        }
    }
    Ok(())
}

/// Return whether the run needs another sample or a retry on the next apply.
fn visit(state: &Path, run: &str, slug: &str) -> bool {
    let dir = state.join("runs").join(run);
    if !valid_run_id(run)
        || !fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir())
        || !record_file::read_json(&dir.join("record.json")).is_ok_and(|row| is_origin_copy(&row))
    {
        return false;
    }
    let queue = chain_record::owned(state, run, true)
        .remove(LandingQueue::FILE)
        .and_then(|row| serde_json::from_value::<Receipt<LandingQueue>>(row).ok());
    if queue
        .as_ref()
        .is_none_or(|row| row.common.state != "merged")
        && !dir.join("chain").join(Install::FILE).exists()
    {
        return false;
    }
    let previous = chain_record::read::<Install>(state, run).ok().flatten();
    let common = queue
        .as_ref()
        .map(|row| &row.common)
        .or_else(|| previous.as_ref().map(|row| &row.common));
    if !common.is_some_and(|row| row.repository.eq_ignore_ascii_case(slug)) {
        return false;
    }
    // Stage 2d supplies the exact landing and transport. This path cannot use host coverage yet.
    let scope = Err("authoritative merged writer/head/PR/run result unavailable".into());
    let (event, state, reason, retry) = match observe(
        state,
        run,
        queue.as_ref(),
        scope,
        &Coverage::new(),
        Utc::now(),
    ) {
        Ok(Some(row)) => (
            "install_watch",
            Some(row.common.state),
            row.common.reason,
            !row.detail.entries.is_empty(),
        ),
        Ok(None) => return false,
        Err(reason) => ("install_watch_save_failed", None, Some(reason), true),
    };
    eprintln!(
        "{}",
        json!({"event":event,"run":run,"state":state,"reason":reason})
    );
    retry
}
