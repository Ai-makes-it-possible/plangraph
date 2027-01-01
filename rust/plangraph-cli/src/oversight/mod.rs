//! File-backed findings and timed host checks.

pub(crate) mod checks;
mod clock;
mod collect;
mod config;
mod finding;
mod inbox;
mod inbox_ack;
mod inbox_view;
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
mod inbox_authority_tests;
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
use inbox::Store;
use inbox_ack::{acknowledge, remote_ack};
use inbox_view::{inbox_text, InboxOwnership};
use probe::SystemProbe;
use runner::{run_checks, runner_line, Runtime};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const CHECKS_ENV: &str = "PLANGRAPH_OVERSIGHT_CHECKS";
pub(crate) use checks::ready::observe as landing_waiting;
pub(crate) use checks::ready::release_gate;
pub use release::host_profile_observation;
#[cfg(target_os = "linux")]
pub(crate) use release::installed_live;
pub(crate) use release::live_page_alarm;
pub(crate) use release::release_set;
pub(crate) use release::{release_failure, release_recovered, release_reprobe, ReprobeObservation};

const USAGE: &str = "usage: plangraph oversight run --due | run --check ID | inbox --role ROLE [--hosts all] [--json [--coverage]] [--open] [--actionable] | ack ID [--host HOST] --item KEY [--lesson LE] [--fix SHA] | collect | baseline --accept | handoff-check | writers";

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
    let host = host_label(env);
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
            for candidate in &report.deletion_candidates {
                println!("{}", candidate.line(&runtime.host));
            }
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
        "inbox" => inbox_view::command(&store, &config_dir, env, host, args, clock)?,
        "handoff-check" if args.is_empty() => {
            let inbox = store.read()?;
            let mut blocked = false;
            for row in inbox.list("overseer", clock.now()) {
                let unacknowledged =
                    row.is_open() && row.check == checks::friction::ID && row.ack.is_none();
                let blind = row.is_open()
                    && (row.probe.as_deref() == Some(checks::friction::ID)
                        || row.check == "oversight.flood");
                if unacknowledged || blind {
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
            let flags = options(
                args,
                &[
                    "--item",
                    "--lesson",
                    "--fix",
                    "--role",
                    "--host",
                    "--opening",
                ],
                &["--local-only"],
            )?;
            let local = collect::local_target(&config_dir, host);
            if flags.contains_key("--local-only")
                && explicit_host_label(env).is_some_and(|name| !local.answers_to(name))
            {
                return Err("explicit host identity conflicts with the local inventory".into());
            }
            let opening = acknowledge(
                &store,
                (&local, clock.now()),
                id,
                &flags,
                || collect::targets(&config_dir),
                collect::remote,
                remote_ack,
            )?;
            if flags.contains_key("--local-only") {
                println!("{}", opening.confirmation(id));
            } else {
                println!("ACK {id}");
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

/// Open overseer findings for the role-based resume digest.
pub(crate) fn open_inbox(home: &Path, now: i64) -> Result<Vec<String>, String> {
    let env_path = std::env::var_os("PLANGRAPH_ENV_FILE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".config/plangraph/plangraph.env"));
    let process: Vec<_> = [
        CHECKS_ENV,
        "XDG_CONFIG_HOME",
        "PLANGRAPH_HOST_NAME",
        "HOSTNAME",
    ]
    .into_iter()
    .filter_map(|key| std::env::var(key).ok().map(|value| (key.into(), value)))
    .collect();
    open_inbox_with_env(home, now, &env_path, &process)
}

/// Keep the stored digest available even when its optional ownership registry cannot be read.
fn open_inbox_with_env(
    home: &Path,
    now: i64,
    env_path: &Path,
    process: &[(String, String)],
) -> Result<Vec<String>, String> {
    let store = Store::new(&home.join(".local/state/plangraph/oversight"));
    let mut lines = vec![runner_line(&store, &SystemClock, "local", None)];
    let env = crate::env::configured(env_path, process.iter().cloned())
        .or_else(|_| crate::env::load_accepted_lines(env_path, process.iter().cloned()))
        .ok();
    let config = env.as_ref().and_then(|env| load_config(env).ok());
    let config_dir = crate::paths::config_from_env(home, env.as_ref().unwrap_or(&BTreeMap::new()));
    let local = collect::local_target(&config_dir, env.as_ref().map_or("local", host_label));
    let ownership = InboxOwnership::new(config.as_ref(), &local, &[], &[]);
    let inbox = store.read()?;
    lines.extend(inbox_text(
        inbox.list("overseer", now),
        &ownership,
        now,
        true,
        false,
    ));
    Ok(lines)
}

fn host_label(env: &BTreeMap<String, String>) -> &str {
    ["PLANGRAPH_HOST_NAME", "HOSTNAME"]
        .into_iter()
        .filter_map(|name| env.get(name))
        .find(|host| config::valid_id(host))
        .map_or("local", String::as_str)
}

fn explicit_host_label(env: &BTreeMap<String, String>) -> Option<&str> {
    env.get("PLANGRAPH_HOST_NAME")
        .map(String::as_str)
        .filter(|name| config::valid_id(name))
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
    match env.get(CHECKS_ENV) {
        Some(path) => Config::parse(&fs::read_to_string(path).map_err(|e| e.to_string())?),
        None => Config::parse(BUILTIN),
    }
}
