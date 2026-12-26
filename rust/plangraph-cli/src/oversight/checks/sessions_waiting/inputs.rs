//! The readings of `sessions.waiting`: the Keeper's work and every computer's writers.
use super::Context;
use crate::oversight::collect::{remote_command, target};
use crate::oversight::writers::Census;
use pg_worker_core::hosts::HostRegistry;
use serde_json::Value;
use std::collections::BTreeMap;
use std::process::Command;
use std::time::Duration;

pub(super) const READY: &str = "v1/ready?fmt=json&agent=1&all=1";
pub(super) const ITEMS: &str = "v1/snapshot?fmt=json&fields=project,state,updated_at&blocks=items";
/// One computer's census has to fit into the check's time.
const CENSUS_LIMIT: Duration = Duration::from_secs(22);
/// One of the two keeper reads: both together end before a census has to.
const READ_LIMIT: Duration = Duration::from_secs(10);

/// The program and arguments that ask one computer, or why it cannot be asked.
type Ask = Result<(String, Vec<String>), String>;
/// What one computer answered, or why it cannot be read.
type Answer = Result<Census, String>;
/// Every computer of the host table with its answer.
type Computers = Result<Vec<(String, Answer)>, String>;

/// What the Keeper says about the projects.
#[derive(Default)]
pub(super) struct Work {
    /// Items that are ready or held by project.
    pub ready: BTreeMap<String, usize>,
    /// The latest item change by project.
    pub changed: BTreeMap<String, i64>,
}

fn rows(ctx: &Context<'_>, path: &str) -> Result<Vec<Value>, String> {
    let body = ctx.probe.keeper_view(path, READ_LIMIT)?;
    let mut answer: Value =
        serde_json::from_slice(&body).map_err(|_| "keeper answer is not JSON")?;
    match answer["items"].take() {
        Value::Array(rows) => Ok(rows),
        _ => Err("keeper answer has no items".into()),
    }
}

fn project(row: &Value) -> Result<&str, String> {
    row["project"]
        .as_str()
        .ok_or_else(|| "keeper item has no project".into())
}

/// Count the ready and the held items of each project and note its latest change.
fn keeper(ctx: &Context<'_>) -> Result<Work, String> {
    let mut work = Work::default();
    for row in rows(ctx, READY)? {
        *work.ready.entry(project(&row)?.into()).or_default() += 1;
    }
    for row in rows(ctx, ITEMS)? {
        let name = project(&row)?;
        if matches!(row["state"].as_str(), Some("claimed" | "running")) {
            *work.ready.entry(name.into()).or_default() += 1;
        }
        let changed = row["updated_at"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok());
        if let Some(at) = changed {
            let latest = work.changed.entry(name.into()).or_insert(at.timestamp());
            *latest = (*latest).max(at.timestamp());
        }
    }
    Ok(work)
}

fn words(command: &Command) -> (String, Vec<String>) {
    let text = |word: &std::ffi::OsStr| word.to_string_lossy().into_owned();
    (
        text(command.get_program()),
        command.get_args().map(text).collect(),
    )
}

/// The census command of every computer of the host table, this one first.
fn commands(ctx: &Context<'_>) -> Result<Vec<(String, Ask)>, String> {
    let config = crate::paths::config_from_env(ctx.home, ctx.env);
    let registry = HostRegistry::load(&config.join("hosts.json")).map_err(|e| e.to_string())?;
    let own = registry.self_host().id.clone();
    let mut local = Command::new(ctx.home.join(".local/bin/plangraph"));
    local.args(["oversight", "writers"]);
    let mut all = vec![(own.clone(), Ok(words(&local)))];
    let others = registry
        .hosts
        .iter()
        .filter(|host| host.id != own && !host.inventory_only());
    for host in others {
        let command = remote_command(&target(host)).map(|mut command| {
            command.arg("writers");
            words(&command)
        });
        all.push((host.id.clone(), command));
    }
    Ok(all)
}

fn census(ctx: &Context<'_>, program: &str, args: &[String]) -> Answer {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = ctx.probe.run_within(program, &args, CENSUS_LIMIT)?;
    if out.code != Some(0) {
        return Err("writer census failed".into());
    }
    let census: Census =
        serde_json::from_str(out.stdout.trim()).map_err(|_| "writer census reply is invalid")?;
    if census.schema != 1 {
        return Err("writer census has another schema".into());
    }
    Ok(census)
}

/// Read the keeper beside the computers, so that the slower of the two bounds the pass.
pub(super) fn read(ctx: &Context<'_>) -> (Result<Work, String>, Computers) {
    std::thread::scope(|scope| {
        let work = scope.spawn(|| keeper(ctx));
        let computers = computers(ctx);
        let work = work
            .join()
            .unwrap_or_else(|_| Err("keeper read panicked".into()));
        (work, computers)
    })
}

/// Ask all computers at once; each answers with its census or why it cannot be read.
fn computers(ctx: &Context<'_>) -> Computers {
    let commands = commands(ctx)?;
    Ok(std::thread::scope(|scope| {
        let asked: Vec<_> = commands
            .iter()
            .map(|(name, command)| {
                let answer = scope.spawn(move || match command {
                    Ok((program, args)) => census(ctx, program, args),
                    Err(error) => Err(error.clone()),
                });
                (name.clone(), answer)
            })
            .collect();
        asked
            .into_iter()
            .map(|(name, answer)| {
                let answer = answer
                    .join()
                    .unwrap_or_else(|_| Err("writer census panicked".into()));
                (name, answer)
            })
            .collect()
    }))
}
