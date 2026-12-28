//! Project progress evidence already available to the live-page publisher.
use crate::feeder::{
    no_progress::{Cause, Reading},
    shadow::Shadow,
    Env, SlowKeeper, Transport,
};
use pg_worker_core::hosts::HostRegistry;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const MAX_AGE: i64 = 600;

#[derive(Default)]
pub(super) struct Projects {
    pub readings: Vec<Reading>,
    pub inventory_readable: bool,
    pub unknown_writer_projects: usize,
    pub unread: BTreeSet<String>,
    pub unread_projects: BTreeSet<(String, &'static str)>,
}

/// Read Keeper's readiness projection and the local registry's Git checkouts.
pub(super) fn read(
    env: &Env,
    plan: Option<&Value>,
    groups: Option<&Value>,
    agents: Option<&Value>,
    now: i64,
) -> Projects {
    let ready = SlowKeeper {
        env,
        max_time_secs: 8,
    }
    .call("ready?fmt=json&all=1", None)
    .ok();
    let home = env.get("HOME").map(Path::new);
    let registry =
        home.and_then(|home| HostRegistry::load(&home.join(".config/plangraph/hosts.json")).ok());
    let shadow_path = env
        .get("PLANGRAPH_FEEDER_SHADOW")
        .map(PathBuf::from)
        .or_else(|| home.map(|home| home.join(".local/state/plangraph/feeder/shadow.json")));
    let shadow = shadow_path
        .and_then(|path| fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice::<Vec<Shadow>>(&bytes).ok())
        .and_then(|rows| {
            rows.into_iter()
                .filter(|row| (0..=MAX_AGE).contains(&now.saturating_sub(row.at)))
                .max_by_key(|row| row.at)
        });
    let quota = shadow.as_ref().and_then(|row| {
        if row.writer_selection["chosen_model"].is_string() {
            return Some(false);
        }
        let skips = row.writer_selection["skipped"].as_array()?;
        if skips
            .iter()
            .any(|entry| matches!(entry["reason"].as_str(), Some("unknown" | "stale")))
        {
            return None;
        }
        Some(!skips.is_empty() && skips.iter().all(|entry| entry["reason"] == "ceiling"))
    });
    let end = Instant::now() + Duration::from_secs(6);
    sample(
        plan,
        groups,
        agents,
        ready.as_ref(),
        quota,
        now,
        |project| {
            let repo = registry.as_ref()?.self_host().repos.get(project)?;
            commit_time(Path::new(&repo.root), end)
        },
    )
}

/// Sample projects independently. Readiness and writer inventory gaps cannot establish an absence.
fn sample(
    plan: Option<&Value>,
    groups: Option<&Value>,
    agents: Option<&Value>,
    ready: Option<&Value>,
    quota_exhausted: Option<bool>,
    now: i64,
    mut commit: impl FnMut(&str) -> Option<Option<i64>>,
) -> Projects {
    let mut result = Projects::default();
    let plan_items = plan
        .filter(|plan| fresh(&plan["generated"], now))
        .and_then(|plan| plan["items"].as_array());
    let Some(plan_items) = plan_items else {
        result.unread.insert("Keeper plan and closures".into());
        return result;
    };
    let groups = groups
        .filter(|groups| groups["schema"] == 1)
        .and_then(|groups| groups["projects"].as_array())
        .filter(|rows| rows.iter().all(|row| row["project"].is_string()));
    let mut projects = BTreeMap::<&str, Vec<&Value>>::new();
    for item in plan_items {
        let Some(project) = item["project"].as_str() else {
            result.unread.insert("Keeper plan project names".into());
            return result;
        };
        if groups.is_some_and(|groups| {
            groups
                .iter()
                .any(|group| group["project"] == project && group["hidden"] == true)
        }) {
            continue;
        }
        projects.entry(project).or_default().push(item);
    }
    let Some(groups) = groups else {
        result
            .unread
            .insert("Owner project pauses (groups.json)".into());
        return result;
    };
    result.inventory_readable = true;
    let ready_items = ready
        .and_then(|ready| ready["items"].as_array())
        .filter(|items| items.iter().all(|row| row["project"].is_string()));
    if ready_items.is_none() {
        result.unread.insert("Keeper ready items".into());
    }
    let fleet = agents
        .filter(|agents| fresh(&agents["generated_at"], now))
        .and_then(|agents| agents["hosts"].as_array())
        .filter(|hosts| !hosts.is_empty());
    let host_fresh = |host: &Value| host["readable"] == true && fresh(&host["collected_at"], now);
    let runs_readable = fleet.is_some_and(|hosts| {
        hosts.iter().all(|host| {
            host_fresh(host)
                && host["agents"].is_array()
                && host["failed_sources"].as_array().is_none_or(Vec::is_empty)
        })
    });
    if !runs_readable {
        result
            .unread
            .insert("Writer inventory (agents.json)".into());
    }
    for source in fleet
        .into_iter()
        .flatten()
        .flat_map(|host| host["failed_sources"].as_array().into_iter().flatten())
        .filter_map(|failure| failure["source"].as_str())
        .filter(|source| {
            !source.is_empty()
                && source.len() <= 40
                && source
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        })
    {
        result
            .unread
            .insert(format!("Writer inventory source {source}"));
    }
    let mut writers = BTreeSet::new();
    for project in fleet
        .into_iter()
        .flatten()
        .filter(|host| host_fresh(host))
        .flat_map(|host| host["agents"].as_array().into_iter().flatten())
        .filter(|run| {
            run["writer"] == true
                && !run["state"]
                    .as_str()
                    .is_some_and(pg_worker_core::run::record::releases_ownership)
        })
        .map(writer_project)
    {
        if let Some(project) = project {
            writers.insert(project);
        } else {
            result.unknown_writer_projects += 1;
        }
    }
    let no_computer = fleet.and_then(|hosts| {
        hosts.iter().try_fold(true, |all_full, host| {
            let places = &host["resources"]["places"];
            let (used, allowed) = places["used"].as_f64().zip(places["allowed"].as_f64())?;
            Some(all_full && used >= allowed)
        })
    });
    if fleet.is_some() && no_computer.is_none() {
        result.unread.insert("Writer places (agents.json)".into());
    }
    if quota_exhausted.is_none() {
        result.unread.insert("Feeder model budget decision".into());
    }

    for (project, items) in projects {
        let paused = groups.iter().any(|group| {
            group["project"] == project && (group["paused"] == true || group["paused"].is_string())
        });
        let writer = writers.contains(project);
        let last_close = items
            .iter()
            .filter_map(|item| {
                timestamp(&item["done_at"]).or_else(|| {
                    (item["state"] == "cancelled")
                        .then(|| timestamp(&item["updated_at"]))
                        .flatten()
                })
            })
            .filter(|at| *at <= now)
            .max();
        let mut row = Reading {
            project: project.into(),
            paused,
            ready: None,
            writer,
            last_commit: None,
            last_close,
            cause: Cause::NoSession,
        };
        if paused || writer {
            result.readings.push(row);
            continue;
        }
        let Some(ready_items) = ready_items else {
            result.readings.push(row);
            continue;
        };
        if ready.is_some_and(|ready| {
            ready["unknown"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|item| item["project"] == project)
        }) {
            result
                .unread_projects
                .insert((project.into(), "Keeper ready items"));
            result.readings.push(row);
            continue;
        }
        let mut candidates = ready_items
            .iter()
            .filter(|row| row["project"] == project)
            .peekable();
        if candidates.peek().is_none() {
            row.ready = Some(false);
            result.readings.push(row);
            continue;
        }
        let Some(last_commit) = commit(project) else {
            result
                .unread_projects
                .insert((project.into(), "Git commits"));
            result.readings.push(row);
            continue;
        };
        row.last_commit = last_commit.filter(|at| *at <= now);
        if !runs_readable || result.unknown_writer_projects > 0 {
            result.readings.push(row);
            continue;
        }
        row.ready = Some(true);
        row.cause = if candidates
            .all(|item| item["operator"] == true || item["waits_on_operator"] == true)
        {
            Cause::WaitsForOwner
        } else if quota_exhausted == Some(true) {
            Cause::ModelUsedUp
        } else if no_computer == Some(true) {
            Cause::NoFreeComputer
        } else {
            Cause::NoSession
        };
        result.readings.push(row);
    }
    result
}

/// A missing or scrubbed project leaves the active writer's scope unknown.
fn writer_project(run: &Value) -> Option<&str> {
    run["project"]
        .as_str()
        .or_else(|| {
            run["item"]
                .as_str()?
                .split_once(':')
                .map(|(project, _)| project)
        })
        .filter(|project| {
            !project.is_empty() && !project.to_ascii_lowercase().contains("[redacted]")
        })
}

/// Parse a source's UTC observation time.
fn timestamp(value: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(|at| at.timestamp())
}

/// Require positive age evidence before absence can be inferred.
fn fresh(value: &Value, now: i64) -> bool {
    timestamp(value).is_some_and(|at| (0..=MAX_AGE).contains(&now.saturating_sub(at)))
}

/// Read the latest local Git commit from any observed branch, with no fetch or checkout.
fn commit_time(repo: &Path, end: Instant) -> Option<Option<i64>> {
    let left = end.checked_duration_since(Instant::now())?;
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .args(["log", "--all", "-1", "--format=%ct"]);
    let output = pg_worker_core::host_command::capture_task(&mut command, left).ok()?;
    if !output.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&output.stdout).ok()?.trim();
    if text.is_empty() {
        Some(None)
    } else {
        text.parse().ok().map(Some)
    }
}

#[cfg(test)]
mod tests;
