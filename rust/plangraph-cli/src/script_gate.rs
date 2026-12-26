//! Maintain the Keeper register and collect one hourly host observation.
#[path = "script_gate_count.rs"]
mod count;
pub(crate) use count::Count;

use crate::{
    feeder::{SlowKeeper, Transport},
    site::{config::SiteConfig, keeper_as::profile_env},
};
use pg_hook::script_gate::{
    authority::{actor, Actor},
    now,
    register::{hash, Kind, Mutation, Snapshot},
    state_dir, Config,
};
use pg_worker_core::{
    lockfile,
    run::record_io::{atomic_write_private, ensure_private_dir},
};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

const ROUTE: &str = "script_gate";

/// Dispatch register changes and counting from the installed Plangraph command.
pub fn run(args: &[String]) -> i32 {
    match dispatch(args) {
        Ok(value) => {
            println!("{value}");
            0
        }
        Err(reason) => {
            eprintln!("script-gate: {reason}");
            1
        }
    }
}

/// Readers can request a count. Register changes require a verified orchestrator.
fn dispatch(args: &[String]) -> Result<Value, String> {
    let config = Config::load().map_err(|_| "host policy unavailable")?;
    let state = state_dir().map_err(|_| "state directory unavailable")?;
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["count"] => count::snapshot(&config, &state).and_then(|report|
            serde_json::to_value(report).map_err(|e| e.to_string())),
        ["count", "--publish"] => {
            let reply = keeper(json!({"op":"sync", "host":config.host}))?;
            cache(&state, &config.host, reply)?;
            let report = count::snapshot(&config, &state)?;
            keeper(json!({"op":"count", "host":config.host, "count":report}))?;
            promote_expired(&config, &state)?;
            Ok(json!(report))
        }
        ["sync"] => {
            let reply = keeper(json!({"op":"sync", "host":config.host}))?;
            cache(&state, &config.host, reply)
        }
        ["gap"] => {
            let register = Snapshot::load(&state, &config.host).map_err(|_| "register unavailable")?;
            Ok(json!(register.rows.iter().filter_map(|row| row.expiry(now(), ||
                pg_hook::script_gate::register::landing_count(&config.main_checkout, &row.main_at_registration))
                .filter(|_| !row.retired).map(|reason| json!({"item":row.item, "reason":reason})))
                .collect::<Vec<_>>()))
        }
        ["register" | "freeze", file, item, function, purpose] => {
            let session = require_orchestrator(&config)?;
            let kind = if args[0] == "freeze" { Kind::Frozen } else { Kind::Repair };
            let mutation = Mutation::Register {
                hash: hash(Path::new(file)).map_err(|_| "script hash unavailable")?,
                purpose: (*purpose).into(),
                item: (*item).into(),
                function: (*function).into(),
                anchor: main_head(&config.main_checkout)?,
                kind,
            };
            mutate(&state, &config, session, mutation)
        }
        ["extend" | "retire", hash] => {
            let session = require_orchestrator(&config)?;
            let hash = (*hash).into();
            let mutation = if args[0] == "extend" {
                Mutation::Extend { hash }
            } else {
                Mutation::Retire { hash }
            };
            mutate(&state, &config, session, mutation)
        }
        _ => Err("usage: plangraph script-gate count [--publish] | sync | gap | freeze|register FILE ITEM FUNCTION PURPOSE | retire|extend HASH".into()),
    }
}

/// Do not derive registration privileges from environment variables or command arguments.
fn require_orchestrator(config: &Config) -> Result<String, String> {
    match actor(config, None) {
        Actor::Orchestrator(id) => Ok(id),
        _ => Err("registration requires a verified orchestrator session".into()),
    }
}

/// Record the observed main tip, leaving all later expiration calculations anchored to it.
fn main_head(repo: &Path) -> Result<String, String> {
    let mut cmd = Command::new("git");
    pg_worker_core::host_command::isolate_git(&mut cmd);
    let output = cmd
        .args(["rev-parse", "--verify", "refs/remotes/origin/main"])
        .current_dir(repo)
        .output()
        .map_err(|_| "main checkout unavailable")?;
    if !output.status.success() {
        return Err("main tip unavailable".into());
    }
    String::from_utf8(output.stdout)
        .map(|head| head.trim().into())
        .map_err(|_| "main tip unavailable".into())
}

/// Submit a checked mutation and project its committed result on this computer.
fn mutate(
    state: &Path,
    config: &Config,
    session: String,
    mutation: Mutation,
) -> Result<Value, String> {
    let reply = keeper(json!({
        "op":"mutate", "host":config.host, "session":session, "mutation":mutation,
    }))?;
    cache(state, &config.host, reply)
}

/// Use existing scoped Keeper transport without printing authentication settings.
fn keeper(body: Value) -> Result<Value, String> {
    keeper_call(ROUTE, Some(body))
}

/// Use the same scoped authentication for register requests and raising expired work.
fn keeper_call(verb: &str, body: Option<Value>) -> Result<Value, String> {
    let home: PathBuf = std::env::home_dir().ok_or("home unavailable")?;
    let site = SiteConfig::load(&home)?;
    let (env, timeout) = profile_env(&home, &site, "router")?;
    let max_time_secs = u32::try_from(timeout.as_secs())
        .ok()
        .filter(|value| *value > 0)
        .ok_or("invalid Keeper request timeout")?;
    SlowKeeper {
        env: &env,
        max_time_secs,
    }
    .call(verb, body)
    .map_err(|_| "Keeper script-gate request refused or unavailable".into())
}

/// Raise a still-open repair item once its registered script has reached the limit.
fn promote_expired(config: &Config, state: &Path) -> Result<(), String> {
    let register = Snapshot::load(state, &config.host).map_err(|_| "register unavailable")?;
    let at = now();
    let mut checked = std::collections::BTreeSet::new();
    for row in register
        .rows
        .iter()
        .filter(|row| !row.retired && row.kind == Kind::Repair)
    {
        if row
            .expiry(at, || {
                pg_hook::script_gate::register::landing_count(
                    &config.main_checkout,
                    &row.main_at_registration,
                )
            })
            .is_none()
            || !checked.insert(&row.item)
        {
            continue;
        }
        if !row
            .item
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b":_-.".contains(&byte))
        {
            return Err("invalid repair item key".into());
        }
        let item = keeper_call(&format!("show?fmt=json&key={}", row.item), None)?;
        if matches!(
            item["state"].as_str(),
            Some("open" | "claimed" | "in_review")
        ) && item["priority"]
            .as_u64()
            .is_some_and(|priority| priority < 10)
        {
            keeper_call("set_priority", Some(json!({"key":row.item, "n":10})))?;
        }
    }
    Ok(())
}

/// Cache only a newer committed projection under the local file lock.
fn cache(state: &Path, host: &str, reply: Value) -> Result<Value, String> {
    let fresh: Snapshot = serde_json::from_value(reply).map_err(|_| "invalid Keeper projection")?;
    if fresh.host != host {
        return Err("Keeper projection belongs to another host".into());
    }
    ensure_private_dir(state).map_err(|_| "script gate state unavailable")?;
    let _guard = lockfile::try_lock(&state.join("register.lock"))
        .map_err(|_| "register lock unavailable")?
        .ok_or("register update in progress")?;
    let cached = Snapshot::load(state, host).map_err(|_| "register unavailable")?;
    let current = if cached.sequence > fresh.sequence {
        cached
    } else {
        fresh
    };
    let bytes = serde_json::to_vec(&current).map_err(|_| "register could not be serialized")?;
    atomic_write_private(&state.join("register.json"), &bytes)
        .map_err(|_| "register could not be published")?;
    Ok(json!({"host":host, "sequence":current.sequence, "entries":current.rows.len()}))
}
