//! File-backed findings and timed host checks.

pub(crate) mod checks;
mod clock;
mod collect;
mod config;
mod finding;
mod inbox;
mod outbox;
mod probe;
mod release;
mod runner;
mod schedule;
mod send;
mod writers;

#[cfg(test)]
mod collect_tests;
#[cfg(test)]
mod inbox_tests;
#[cfg(test)]
mod probe_fake;
#[cfg(test)]
mod runner_tests;
#[cfg(test)]
mod schedule_tests;

use clock::{Clock, SystemClock};
use config::{Config, BUILTIN};
use finding::Finding;
use inbox::Store;
use pg_worker_core::hosts::HostRegistry;
use probe::SystemProbe;
use runner::{run_checks, runner_line, Runtime};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) use checks::ready::observe as landing_waiting;
pub(crate) use checks::ready::release_gate;
pub use release::host_profile_observation;
#[cfg(target_os = "linux")]
pub(crate) use release::installed_live;
pub(crate) use release::live_page_alarm;
pub(crate) use release::{release_failure, release_recovered, release_reprobe, ReprobeObservation};

const USAGE: &str = "usage: plangraph oversight run --due | run --check ID | inbox --role ROLE [--hosts all] [--json [--coverage]] [--open] [--actionable] | ack ID --item KEY [--lesson LE] [--fix SHA] | collect | baseline --accept | handoff-check [--session ID --role ROLE] | writers";

/// Runs the oversight command with the CLI's effective environment.
pub fn run(home: &Path, env: &BTreeMap<String, String>, args: &[String]) -> i32 {
    match command(home, env, args, &SystemClock) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("oversight: {error}");
            2
        }
    }
}

fn command(
    home: &Path,
    env: &BTreeMap<String, String>,
    args: &[String],
    clock: &dyn Clock,
) -> Result<(), String> {
    let store = Store::new(&home.join(".local/state/plangraph/oversight"));
    let config_dir = crate::paths::config_from_env(home, env);
    let host = ["PLANGRAPH_HOST_NAME", "HOSTNAME"]
        .into_iter()
        .filter_map(|name| env.get(name))
        .find(|host| config::valid_id(host))
        .map_or("local", String::as_str);
    let Some((verb, args)) = args.split_first() else {
        return Err(USAGE.into());
    };
    match verb.as_str() {
        "run" => {
            let forced = match args {
                [due] if due == "--due" => None,
                [check, id] if check == "--check" => Some(id.as_str()),
                _ => return Err(USAGE.into()),
            };
            let runtime = Runtime {
                config: load_config(env)?,
                env: env.clone(),
                host: host.into(),
                roles: crate::deploy_manifest::roles::resolve_host_roles(
                    &config_dir,
                    env.get("PG_HOST_ROLES").map(String::as_str),
                )?,
                home: home.into(),
                probe: Arc::new(SystemProbe { env: env.clone() }),
            };
            // Taken before the run waits for its lock: that wait counts against the unit too.
            let end = Instant::now() + send::RUN_LIMIT;
            let runtime = Arc::new(runtime);
            let report = run_checks(clock, Arc::clone(&runtime), &store, forced, CHECK_TIMEOUT)?;
            // The forced `host.load` is a diagnostic: it sends nothing, drains no spool and writes no
            // receipt.
            if forced != Some(checks::HOST_LOAD_ID) {
                let spool = send::spool_dir(|name| env.get(name).map(String::as_str), home);
                let (now, mut log) = (clock.now(), |line: &str| eprintln!("{line}"));
                let sent =
                    send::delivery(&store, &runtime, now, &spool, &report.urgent, end, &mut log)?;
                if let Some(failed) = sent {
                    send::record_unrecorded(&store, &runtime, clock.now(), &failed)?;
                }
            }
            println!(
                "OVERSIGHT checked={} blind={} dropped={}",
                report.checked, report.blind, report.dropped
            );
            if let Some(shadow) = report.shadow {
                println!("FEEDER-SHADOW {shadow}");
            }
            if let Some(hosts) = report.diagnostic {
                println!("HOST-LOAD {hosts}");
            }
            for row in store.read()?.list("overseer", clock.now()) {
                if !row.is_open() || forced.is_some_and(|id| id != row.check) {
                    continue;
                }
                if row.check == checks::ready::ID
                    || row.check == checks::ALPHA_ID
                    || row.check == checks::run_failures::ID
                    || (row.check == "feeder.error" && row.key.contains(":writer-places:"))
                {
                    println!("{}", row.summary);
                } else if row.check == checks::friction::ID && row.ack.is_none() {
                    println!("{} {}", row.id, row.summary);
                }
            }
        }
        "collect" if args.is_empty() => {
            for report in collect::collect(
                &store,
                "overseer",
                clock.now(),
                &collect::targets(&config_dir)?,
                collect::remote,
            )? {
                println!("{}", report.line);
            }
        }
        "baseline" if args == ["--accept"] => {
            if env
                .get("PLANGRAPH_ROLE")
                .is_some_and(|role| role != "overseer")
            {
                return Err("baseline acceptance requires the overseer role".into());
            }
            let probe = SystemProbe { env: env.clone() };
            let failed = checks::units::failed_units(&probe)?;
            inbox::write_json(&home.join(checks::units::BASELINE), &failed)?;
            println!("BASELINE accepted {} failed units", failed.len());
        }
        "inbox" => {
            let role = options(
                args,
                &["--role", "--hosts"],
                &["--json", "--open", "--actionable", "--coverage"],
            )?;
            let target = role.get("--role").copied().unwrap_or("overseer");
            // Who answers: a caller on another host takes no reply that names a different one.
            let named = env
                .get("PLANGRAPH_HOST_NAME")
                .filter(|name| config::valid_id(name))
                .cloned()
                .or_else(|| {
                    let registry = HostRegistry::load(&config_dir.join("hosts.json")).ok()?;
                    // The canonical id: `self` may be an alias that no runner line can carry.
                    Some(registry.self_host().id.clone())
                });
            let line = runner_line(&store, clock, host, named.as_deref());
            let all_hosts = role.get("--hosts") == Some(&"all");
            let show_coverage = all_hosts && !role.contains_key("--json") && target == "overseer";
            let export_coverage = role.contains_key("--coverage");
            if export_coverage && (all_hosts || !role.contains_key("--json")) {
                return Err(USAGE.into());
            }
            let local_coverage = (show_coverage || export_coverage)
                .then(|| runner::feeder_comparison(&store))
                .flatten()
                .filter(|_| line.starts_with("RUNNER OK"));
            println!("{line}");
            let remote = match role.get("--hosts").copied() {
                Some("all") => collect::collect(
                    &store,
                    target,
                    clock.now(),
                    &collect::targets(&config_dir)?,
                    if show_coverage {
                        collect::remote_with_coverage
                    } else {
                        collect::remote
                    },
                )?,
                None => Vec::new(),
                _ => return Err(USAGE.into()),
            };
            for report in &remote {
                println!("{}", report.line);
            }
            if show_coverage {
                for line in collect::feeder_coverage(
                    &config_dir,
                    &remote,
                    local_coverage.as_ref(),
                    clock.now(),
                ) {
                    println!("{line}");
                }
            }
            let inbox = store.read()?;
            let rows = inbox
                .list(target, clock.now())
                .into_iter()
                .chain(remote.iter().flat_map(|report| {
                    report
                        .findings
                        .iter()
                        .filter(|row| row.check != "oversight.stale")
                }))
                .filter(|row| !role.contains_key("--open") || row.is_open())
                .filter(|row| !role.contains_key("--actionable") || row.ack.is_none())
                .collect::<Vec<_>>();
            if role.contains_key("--json") {
                println!(
                    "{}",
                    serde_json::to_string(&rows).map_err(|e| e.to_string())?
                );
                if let Some(evidence) = local_coverage.filter(|_| export_coverage) {
                    println!("FEEDER-SHADOW {evidence}");
                }
            } else {
                for row in rows {
                    println!("{}", inbox_line(row, clock.now()));
                }
            }
        }
        "handoff-check" => {
            let scope = options(args, &["--session", "--role"], &[])?;
            let ready = match (scope.get("--session"), scope.get("--role")) {
                (None, None) => None,
                (Some(&sid), Some(&role)) if !sid.trim().is_empty() && !role.trim().is_empty() => {
                    Some((sid, role))
                }
                _ => return Err(USAGE.into()),
            };
            let inbox = store.read()?;
            let mut blocked = false;
            for row in inbox.list("overseer", clock.now()) {
                let unacknowledged =
                    row.is_open() && row.check == checks::friction::ID && row.ack.is_none();
                let blind = row.is_open()
                    && (row.probe.as_deref() == Some(checks::friction::ID)
                        || row.check == "oversight.flood");
                if !blind
                    && unacknowledged
                    && ready.is_some_and(|(sid, role)| {
                        checks::friction::belongs_elsewhere(&row.evidence, sid, role)
                    })
                {
                    eprintln!("handoff-check: warning: {} {}", row.id, row.summary);
                } else if unacknowledged || blind {
                    println!("{} {}", row.id, row.summary);
                    blocked = true;
                }
            }
            if blocked {
                return Err(
                    "handoff blocked by unacknowledged friction or incomplete oversight".into(),
                );
            }
        }
        "writers" if args.is_empty() => writers::print(home, env)?,
        "ack" => {
            let (id, args) = args.split_first().ok_or(USAGE)?;
            let flags = options(args, &["--item", "--lesson", "--fix", "--role"], &[])?;
            let role = flags.get("--role").copied().unwrap_or("overseer");
            let local = store.edit(|inbox| {
                if !inbox.contains(id) {
                    return Ok(false);
                }
                inbox.ack(
                    id,
                    role,
                    clock.now(),
                    flags.get("--item").copied(),
                    flags.get("--lesson").copied(),
                    flags.get("--fix").copied(),
                )?;
                Ok(true)
            })?;
            if !local {
                let targets = collect::targets(&config_dir)?;
                let target = match collect::cached_target(&store, role, id, &targets)? {
                    Some(target) => target,
                    None => collect::fresh_target(&targets, role, id, collect::remote)?
                        .ok_or("finding not found")?,
                };
                collect::remote_ack(target, role, id, &flags)?;
            }
            println!("ACK {id}");
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

/// Open overseer findings for the role-based resume digest.
pub(crate) fn open_inbox(home: &Path, now: i64) -> Result<Vec<String>, String> {
    let store = Store::new(&home.join(".local/state/plangraph/oversight"));
    let mut lines = vec![runner_line(&store, &SystemClock, "local", None)];
    lines.extend(
        store
            .read()?
            .list("overseer", now)
            .into_iter()
            .filter(|row| row.is_open())
            .map(|row| inbox_line(row, now)),
    );
    Ok(lines)
}

/// File an advisory observation from a completed CI run in the overseer inbox.
pub(crate) fn record_ci_timing(
    state: &Path,
    run: u64,
    attempt: u64,
    message: &str,
    evidence: serde_json::Value,
) -> Result<(), String> {
    let store = Store::new(&state.join("oversight"));
    store.edit(|inbox| {
        let reading = inbox::Reading {
            host: "ci",
            check: "ci.test-timing",
            probe: None,
            dedup: "<check>:<normalized reason>",
            to: &["overseer".into()],
            now: SystemClock.now(),
            period: 3600,
            clear_after: 1,
        };
        let mut signal = finding::Signal::new(
            &format!("{run}-{attempt}"),
            finding::Severity::Info,
            message,
        );
        signal.evidence = evidence;
        inbox.observe_with_coverage(&reading, vec![signal], false);
        Ok(())
    })
}

/// Render one stored finding exactly as in the textual inbox.
fn inbox_line(row: &Finding, now: i64) -> String {
    if row.check == checks::ready::ID {
        return row.summary.clone();
    }
    let age = now.saturating_sub(row.first_seen.timestamp()).max(0);
    format!(
        "{} {} {} {} count={} {} {}",
        row.severity.label(),
        age,
        row.id,
        row.check,
        row.count,
        row.status(),
        row.summary
    )
}

fn options<'a>(
    args: &'a [String],
    values: &[&str],
    toggles: &[&str],
) -> Result<BTreeMap<&'a str, &'a str>, String> {
    let mut flags = BTreeMap::new();
    let mut args = args.iter();
    while let Some(flag) = args.next().map(String::as_str) {
        let value = if values.contains(&flag) {
            args.next()
                .map(String::as_str)
                .filter(|arg| !arg.starts_with("--"))
                .ok_or(USAGE)?
        } else if toggles.contains(&flag) {
            ""
        } else {
            return Err(USAGE.into());
        };
        if flags.insert(flag, value).is_some() {
            return Err(USAGE.into());
        }
    }
    Ok(flags)
}

fn load_config(env: &BTreeMap<String, String>) -> Result<Config, String> {
    match env.get("PLANGRAPH_OVERSIGHT_CHECKS") {
        Some(path) => Config::parse(&fs::read_to_string(path).map_err(|e| e.to_string())?),
        None => Config::parse(BUILTIN),
    }
}
