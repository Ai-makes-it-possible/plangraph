//! The keeper host's oversight runner, watched from another host: a runner cannot report
//! that it no longer starts.
use super::{Context, Observation, Severity};
use crate::deploy_manifest::roles::registry_host_roles;
use crate::oversight::collect;
use crate::oversight::finding::{Remind, Signal};
use pg_worker_core::hosts::{HostEntry, HostRegistry};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

pub(in crate::oversight::checks) const ID: &str = "oversight.keeper-runner";
/// No check sends to this role: the answer is the runner line and an empty list, however large
/// the real inboxes grow.
const ROLE: &str = "runner-watch";

#[derive(Clone, Default, Deserialize, Serialize)]
struct Seen {
    failures: i64,
}

/// Alarm when the keeper host's runner heartbeat stays stale or cannot be read.
pub(in crate::oversight::checks) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let mut seen: BTreeMap<String, Seen> = serde_json::from_value::<Option<_>>(ctx.prior.clone())
        .map_err(|_| "invalid keeper runner state")?
        .unwrap_or_default();
    let mut signals = Vec::new();
    // The keeper host watches its own unit with `oversight.unit`.
    if !ctx.roles.contains("keeper") {
        for host in keepers(ctx)? {
            let state = seen.entry(host.id.clone()).or_default();
            let Some(reason) = fault(ctx, &host) else {
                *state = Seen::default();
                continue;
            };
            state.failures = state.failures.saturating_add(1);
            if state.failures < ctx.check.limit {
                continue;
            }
            let text = format!("oversight runner on keeper host {}: {reason}", host.id);
            let mut signal = Signal::new(&host.id, Severity::Urgent, &text);
            signal.remind = Some(Remind::Full);
            signal.evidence = json!({"host": host.id, "failures": state.failures});
            signals.push(signal);
        }
    }
    Ok(Observation {
        signals,
        data: json!(seen),
        complete: true,
        blind: None,
    })
}

/// The other registry hosts that hold the keeper role; finding none is a blind watch.
fn keepers(ctx: &Context<'_>) -> Result<Vec<HostEntry>, String> {
    let path = crate::paths::config_from_env(ctx.home, ctx.env).join("hosts.json");
    let bytes = ctx
        .probe
        .read_file(&path)?
        .ok_or("no host registry names the keeper host")?;
    let text = String::from_utf8(bytes).map_err(|_| "host registry is not UTF-8")?;
    let registry =
        HostRegistry::from_json_str(&text).map_err(|error| format!("host registry: {error}"))?;
    let own = registry.self_host().id.clone();
    let keepers: Vec<_> = registry
        .hosts
        .into_iter()
        .filter(|host| host.id != own)
        .filter(|host| registry_host_roles(host).is_ok_and(|roles| roles.contains("keeper")))
        .collect();
    if keepers.is_empty() {
        return Err("no registry host has the keeper role in env.PG_HOST_ROLES".into());
    }
    Ok(keepers)
}

/// Why the runner on `host` cannot be called alive, or `None` for a fresh heartbeat.
fn fault(ctx: &Context<'_>, host: &HostEntry) -> Option<String> {
    const UNREADABLE: &str = "its heartbeat cannot be read";
    // A keeper the registry gives no route is as silent as one that does not answer.
    let target = collect::target(host);
    let Ok(mut command) = collect::remote_command(&target) else {
        return Some(UNREADABLE.into());
    };
    command.args(["inbox", "--role", ROLE, "--json"]);
    let program = command.get_program().to_string_lossy().into_owned();
    let args: Vec<_> = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let output = ctx.probe.run(&program, &args);
    let Some(output) = output.ok().filter(|output| output.code == Some(0)) else {
        return Some(UNREADABLE.into());
    };
    match collect::parse_remote(&output.stdout, &target, ROLE) {
        Err(error) => Some(format!("{UNREADABLE}: {error}")),
        Ok(report) if report.line.starts_with("RUNNER STALE") => {
            Some("its heartbeat is stale".into())
        }
        Ok(_) => None,
    }
}

#[cfg(test)]
#[path = "keeper_runner_tests.rs"]
mod tests;
