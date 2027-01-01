//! `host.ready_fresh`: whether the readiness reports this computer places by are current.
//! A worker needs its own report; the Keeper computer needs one for every placement host.
//! A report older than the sweep interval plus two missed sweeps is a finding, and so is a
//! missing one. It reads files only.

use super::{Context, Observation};
use crate::oversight::finding::{Severity, Signal};
use pg_worker_core::hosts::{HostEntry, HostRegistry};
use serde_json::json;
use std::path::Path;

pub(super) const ID: &str = "host.ready_fresh";
/// The sweep timer starts a sweep 60 seconds after the previous one ends.
const SWEEP_SECONDS: i64 = 60;
/// One expected sweep and two missed ones.
const MAX_AGE_SECONDS: i64 = SWEEP_SECONDS * 3;

/// Whether the entry carries a deployment role token, as the readiness route reads it.
fn has_deploy_role(host: &HostEntry, role: &str) -> bool {
    host.env.get("PG_HOST_ROLES").is_some_and(|roles| {
        roles
            .split(|c: char| c == ',' || c.is_whitespace())
            .any(|value| value == role)
    })
}

/// The computers whose report this computer reads when it places work.
fn expected(registry: &HostRegistry) -> Vec<&HostEntry> {
    let me = registry.self_host();
    registry
        .hosts
        .iter()
        .filter(|host| !host.orchestration_only && !host.inventory_only())
        .filter(|host| host.id == me.id || has_deploy_role(me, "keeper"))
        .collect()
}

/// The age of the newest report under the host's name or one of its aliases, or why none reads.
fn age(dir: &Path, host: &HostEntry, now: i64) -> Result<i64, String> {
    let newest = std::iter::once(&host.id)
        .chain(&host.aliases)
        .filter_map(|name| std::fs::read(dir.join(format!("{name}.json"))).ok())
        .filter_map(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .filter_map(|row| {
            let at = row["checked_at"].as_str()?;
            chrono::DateTime::parse_from_rfc3339(at).ok()
        })
        .map(|at| at.timestamp())
        .max();
    newest
        .map(|at| now - at)
        .ok_or_else(|| "no readable host-ready report".to_owned())
}

/// One warning per computer whose report is missing, unreadable or too old.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let config = crate::paths::config_from_env(ctx.home, ctx.env);
    let path = config.join("hosts.json");
    if !path.try_exists().map_err(|error| error.to_string())? {
        return Ok(Observation {
            signals: Vec::new(),
            data: serde_json::Value::Null,
            complete: true,
            blind: None,
        });
    }
    let registry = HostRegistry::load(&path).map_err(|error| format!("host registry: {error}"))?;
    let dir = ctx.home.join(".local/state/plangraph/host-ready");
    let mut signals = Vec::new();
    for host in expected(&registry) {
        let text = match age(&dir, host, ctx.now) {
            Ok(age) if age <= MAX_AGE_SECONDS => continue,
            Ok(age) => format!(
                "the host-ready report of {} is {age} s old; a sweep runs every {SWEEP_SECONDS} s",
                host.id
            ),
            Err(reason) => format!("{}: {reason}", host.id),
        };
        let mut signal = Signal::new(&host.id, Severity::Warn, &text);
        signal.evidence = json!({"max_age_seconds": MAX_AGE_SECONDS});
        signals.push(signal);
    }
    Ok(Observation {
        signals,
        data: serde_json::Value::Null,
        complete: true,
        blind: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oversight::{
        config::{Config, BUILTIN},
        probe_fake::FakeProbe,
    };
    use serde_json::{json, Value};

    const NOW: i64 = 1_800_000_000;

    /// A registry of a Keeper computer and two workers; `me` names this computer.
    fn registry(me: &str) -> String {
        let entry = |id: &str, roles: &str, extra: Value| {
            let mut row = json!({
                "id": id, "class": "worker", "roles": ["implement"], "aliases": [],
                "transport": "local", "os": "linux", "state_dir": "/tmp/x",
                "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 0, "max_sessions": 1,
                         "mem_floor_mb": 1024},
                "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1, "repos": {},
                "remote_placement": true, "env": {"PG_HOST_ROLES": roles},
            });
            row.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            row
        };
        json!({"version": 1, "self": me, "hosts": [
            entry("keeper-1", "keeper", json!({"orchestration_only": true, "roles": []})),
            entry("worker-a", "worker", json!({})),
            entry("worker-b", "worker", json!({"aliases": ["b-old"]})),
        ]})
        .to_string()
    }

    fn put(home: &Path, path: &str, text: &str) {
        let path = home.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A report made `age` seconds before NOW.
    fn report(home: &Path, name: &str, age: i64) {
        let at = chrono::DateTime::from_timestamp(NOW - age, 0)
            .unwrap()
            .to_rfc3339();
        put(
            home,
            &format!(".local/state/plangraph/host-ready/{name}.json"),
            &json!({"host": name, "ok": true, "checked_at": at}).to_string(),
        );
    }

    /// The subjects one pass on computer `me` names.
    fn subjects(home: &Path, me: &str) -> Vec<String> {
        put(home, ".config/plangraph/hosts.json", &registry(me));
        let config = Config::parse(BUILTIN).unwrap();
        let ctx = Context {
            check: config.check.iter().find(|row| row.id == ID).unwrap(),
            config: &config,
            probe: &FakeProbe::default(),
            env: &Default::default(),
            home,
            host: me,
            roles: &Default::default(),
            prior: serde_json::Value::Null,
            now: NOW,
            heartbeat_age: None,
        };
        let mut found: Vec<String> = evaluate(&ctx)
            .unwrap()
            .signals
            .iter()
            .map(|s| s.subject.clone())
            .collect();
        found.sort();
        found
    }

    #[test]
    fn a_worker_is_warned_when_its_own_report_is_over_two_missed_sweeps_old() {
        let home = tempfile::tempdir().unwrap();
        report(home.path(), "worker-a", MAX_AGE_SECONDS);
        assert!(subjects(home.path(), "worker-a").is_empty(), "at the limit");
        report(home.path(), "worker-a", MAX_AGE_SECONDS + 1);
        assert_eq!(subjects(home.path(), "worker-a"), ["worker-a"]);
    }

    #[test]
    fn a_missing_report_is_a_finding_and_another_workers_report_is_not_read() {
        let home = tempfile::tempdir().unwrap();
        report(home.path(), "worker-b", 400);
        assert_eq!(subjects(home.path(), "worker-a"), ["worker-a"]);
    }

    #[test]
    fn the_keeper_computer_reads_a_report_for_every_placement_host_under_any_alias() {
        let home = tempfile::tempdir().unwrap();
        report(home.path(), "worker-a", 30);
        report(home.path(), "b-old", 30);
        assert!(subjects(home.path(), "keeper-1").is_empty());
        report(home.path(), "worker-a", 500);
        report(home.path(), "b-old", 500);
        assert_eq!(subjects(home.path(), "keeper-1"), ["worker-a", "worker-b"]);
    }
}
