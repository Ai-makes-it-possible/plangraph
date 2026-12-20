//! Bounded readers for operational health inputs.
use super::{timestamp, Context, Train, HOUR};
use crate::ci_watch::github::{repository, same_head_repository, Gh, Github};
use crate::land::{
    git,
    waiting::{Status, Waiting},
};
use crate::oversight::{
    checks::{ready as ready_check, repo as repo_check},
    inbox::{read_json, required_entries},
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Identify the forge from the configured checkout, independently of the unit's working directory.
pub(super) fn forge(ctx: &Context<'_>) -> Result<(Gh, PathBuf), String> {
    let repo = repo_check::checkout(ctx);
    let configured = ctx
        .probe
        .setting("PLANGRAPH_THROUGHPUT_REPO")
        .filter(|slug| !slug.is_empty());
    let forge = if let Some(slug) = configured {
        Gh {
            repo: repository(slug)?,
        }
    } else {
        repo_check::source(&repo, "main", ctx.env)?.gh
    };
    Ok((forge, repo))
}

/// Recognize the operating model's train branches, including manually cut beta PRs.
fn train(row: &Value, slug: &str) -> bool {
    row["base"]["ref"] == "main"
        && same_head_repository(row, slug)
        && row["head"]["ref"].as_str().is_some_and(|name| {
            name == "beta" || name == "beta-2" || name.starts_with("land/train-")
        })
}

/// Read open trains and enough closed PRs to cover the age threshold and the daily window.
pub(super) fn trains(mut source: Gh, now: i64, limit: i64) -> Result<Vec<Train>, String> {
    let mut rows = source.pages("pulls?state=open&base=main&per_page=100", None)?;
    let cutoff = now.saturating_sub(limit.max(24 * HOUR));
    let mut complete = false;
    for page in 1..=5 {
        let url = format!(
            "pulls?state=closed&base=main&sort=updated&direction=desc&per_page=100&page={page}"
        );
        let closed = source.page(&url, None)?;
        complete = closed.len() < 100
            || closed
                .last()
                .and_then(|row| timestamp(&row["updated_at"]))
                .is_some_and(|at| at < cutoff);
        rows.extend(closed.into_iter().filter(|row| {
            timestamp(&row["merged_at"]).is_some_and(|at| at >= cutoff && at <= now)
        }));
        if complete {
            break;
        }
    }
    if !complete {
        return Err("closed PR sample does not cover the train observation window".into());
    }
    rows.iter()
        .filter(|row| train(row, &source.repo))
        .map(|row| {
            Ok(Train {
                number: row["number"].as_u64().ok_or("train PR has no number")?,
                head: row["head"]["sha"]
                    .as_str()
                    .ok_or("train PR has no head")?
                    .to_owned(),
                landed: timestamp(&row["merged_at"]),
            })
        })
        .collect()
}

/// Use the established acceptance and CI projection, and require the head to be in alpha.
pub(super) fn ready(
    ctx: &Context<'_>,
    repo: &Path,
    slug: &str,
) -> Result<(Vec<u64>, Option<String>), String> {
    let accept_dir = ctx.env.get("PG_LAND_ACCEPT_DIR").map(Path::new);
    let single = ctx.env.get("PG_LAND_SINGLE_SEAT").map(String::as_str);
    let (rows, coverage) =
        ready_check::observe_in_repository(ctx.home, repo, slug, ctx.now, accept_dir, single)?;
    let alpha = git::out(
        repo,
        &["rev-parse", "--verify", "refs/remotes/origin/alpha"],
    )?;
    let (prs, ancestry) = ready_in_alpha(repo, &mut Gh { repo: slug.into() }, &alpha, rows)?;
    Ok((prs, coverage.or(ancestry)))
}

/// Keep ready heads known to be in alpha, using forge ancestry when objects are absent locally.
pub(super) fn ready_in_alpha(
    repo: &Path,
    forge: &mut impl Github,
    alpha: &str,
    rows: Vec<Waiting>,
) -> Result<(Vec<u64>, Option<String>), String> {
    let mut prs = Vec::new();
    let mut unresolved = Vec::new();
    for row in rows {
        if let Status::Ready(pr) = row.status {
            match ready_check::contains(repo, forge, &row.head, alpha, true) {
                Ok(Some(true)) => prs.push(pr),
                Ok(Some(false)) => (),
                Ok(None) | Err(_) => unresolved.push(pr),
            }
        }
    }
    prs.sort_unstable();
    prs.dedup();
    let blind = (!unresolved.is_empty())
        .then(|| format!("alpha ancestry unresolved for ready PRs {unresolved:?}"));
    Ok((prs, blind))
}

/// Read main push test workflows created within the 24-hour window.
pub(super) fn main_attempts(
    source: &mut Gh,
    window: std::ops::Range<i64>,
) -> Result<Vec<(u64, u64)>, String> {
    let cutoff = chrono::DateTime::from_timestamp(window.start, 0)
        .ok_or("CI window outside calendar range")?
        .format("%Y-%m-%dT%H:%M:%SZ");
    let rows = source.pages(&format!("actions/workflows/tests.yml/runs?branch=main&event=push&created=%3E%3D{cutoff}&per_page=100"),
        Some("workflow_runs"))?;
    if rows.len() >= 1000 {
        return Err("main CI window reached its forge limit".into());
    }
    let mut runs = BTreeMap::new();
    for row in rows {
        let at = timestamp(&row["created_at"]).ok_or("CI run lacks creation time")?;
        if window.contains(&at) {
            let id = row["id"].as_u64().ok_or("CI run lacks ID")?;
            let attempt = row["run_attempt"]
                .as_u64()
                .filter(|&n| n > 0)
                .ok_or("CI run lacks attempt count")?;
            runs.insert(id, attempt);
        }
    }
    Ok(runs.into_iter().collect())
}

/// Native supervisor records are authoritative for turn counts and review queue timestamps.
pub(in crate::oversight) fn runs(
    ctx: &Context<'_>,
) -> Result<(Vec<Value>, Option<String>), String> {
    let state = spawn_state(ctx, Some("PLANGRAPH_STATE_DIR"));
    read_runs(&state.join("runs"))
}

/// Missing runner state is a coverage failure, whereas a present empty inventory is valid.
pub(in crate::oversight) fn read_runs(root: &Path) -> Result<(Vec<Value>, Option<String>), String> {
    let dirs = required_entries(root, true)
        .map_err(|error| format!("run record directory unavailable: {error}"))?;
    let mut rows = Vec::new();
    let mut invalid = 0;
    for dir in dirs {
        match read_json::<Value>(&dir.join("record.json")) {
            Ok(Some(row)) if row.is_object() => rows.push(row),
            Ok(None) => (),
            _ => invalid += 1,
        }
    }
    Ok((
        rows,
        (invalid > 0).then(|| format!("{invalid} native run records are unreadable")),
    ))
}

/// Resolve the spawner state and, for older inventories, honor a legacy state override.
pub(in crate::oversight::checks) fn spawn_state(
    ctx: &Context<'_>,
    legacy_setting: Option<&str>,
) -> PathBuf {
    let setting = |name| ctx.env.get(name).filter(|path| !path.is_empty());
    setting("PLANGRAPH_SPAWN_STATE")
        .or_else(|| legacy_setting.and_then(setting))
        .map(PathBuf::from)
        .or_else(|| setting("XDG_STATE_HOME").map(|path| Path::new(path).join("plangraph")))
        .unwrap_or_else(|| crate::host_sync::release::state_path(ctx.home))
}
