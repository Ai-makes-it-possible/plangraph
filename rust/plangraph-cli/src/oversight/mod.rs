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
use config::{Config, RegistryOwner, BUILTIN};
use finding::Finding;
use inbox::{Inbox, Store};
use pg_worker_core::hosts::HostRegistry;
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
pub(crate) use release::{release_failure, release_recovered, release_reprobe, ReprobeObservation};

const USAGE: &str = "usage: plangraph oversight run --due | run --check ID | inbox --role ROLE [--hosts all] [--json [--coverage]] [--open] [--actionable] | ack ID --item KEY [--lesson LE] [--fix SHA] | collect | baseline --accept | handoff-check | writers";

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
            let targets = match role.get("--hosts").copied() {
                Some("all") => collect::targets(&config_dir)?,
                None => Vec::new(),
                _ => return Err(USAGE.into()),
            };
            let remote = if all_hosts {
                collect::collect(
                    &store,
                    target,
                    clock.now(),
                    &targets,
                    if !role.contains_key("--json") {
                        collect::remote_with_coverage
                    } else {
                        collect::remote
                    },
                )?
            } else {
                Vec::new()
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
            let now = clock.now();
            let mut rows = inbox_rows(&inbox, &remote, target, now);
            let open_only = role.contains_key("--open");
            let actionable = role.contains_key("--actionable");
            if role.contains_key("--json") {
                rows.retain(|row| inbox::visible(row, open_only, actionable));
                let json = if export_coverage {
                    let config = load_config(env).ok();
                    let rows: Vec<_> =
                        rows.iter()
                            .copied()
                            .cloned()
                            .map(|mut exported| {
                                let names = [Some(host), named.as_deref()];
                                if names.into_iter().flatten().any(|name| {
                                    pg_worker_core::hosts::same_name(name, &exported.host)
                                }) {
                                    record_registry_owner(&mut exported, config.as_ref());
                                }
                                exported
                            })
                            .collect();
                    serde_json::to_string(&rows)
                } else {
                    serde_json::to_string(&rows)
                };
                println!("{}", json.map_err(|e| e.to_string())?);
                if let Some(evidence) = local_coverage.filter(|_| export_coverage) {
                    println!("FEEDER-SHADOW {evidence}");
                }
            } else {
                let config = load_config(env).ok();
                let ownership = InboxOwnership::new(config.as_ref(), &targets, &remote);
                for line in inbox_text(rows, &ownership, now, open_only, actionable) {
                    println!("{line}");
                }
            }
        }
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
            let flags = options(args, &["--item", "--lesson", "--fix", "--role"], &[])?;
            acknowledge(
                &store,
                clock.now(),
                id,
                &flags,
                || collect::targets(&config_dir),
                collect::remote,
                collect::remote_ack,
            )?;
            println!("ACK {id}");
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

/// Acknowledge the local constituent or route the exact ID to its cached or live emitter.
fn acknowledge(
    store: &Store,
    now: i64,
    id: &str,
    flags: &BTreeMap<&str, &str>,
    targets: impl FnOnce() -> Result<Vec<collect::Target>, String>,
    fetch: impl FnMut(&collect::Target, &str) -> Result<String, String>,
    send: impl FnOnce(&collect::Target, &str, &str, &BTreeMap<&str, &str>) -> Result<(), String>,
) -> Result<(), String> {
    let role = flags.get("--role").copied().unwrap_or("overseer");
    let local = store.edit(|inbox| {
        if !inbox.contains(id) {
            return Ok(false);
        }
        inbox.ack(
            id,
            role,
            now,
            flags.get("--item").copied(),
            flags.get("--lesson").copied(),
            flags.get("--fix").copied(),
        )?;
        Ok(true)
    })?;
    if local {
        return Ok(());
    }
    let targets = targets()?;
    let target = match collect::cached_target(store, role, id, &targets)? {
        Some(target) => target,
        None => collect::fresh_target(&targets, role, id, fetch)?.ok_or("finding not found")?,
    };
    send(target, role, id, flags)
}

/// Open overseer findings for the role-based resume digest.
pub(crate) fn open_inbox(home: &Path, now: i64) -> Result<Vec<String>, String> {
    let env_path = std::env::var_os("PLANGRAPH_ENV_FILE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".config/plangraph/plangraph.env"));
    let process = std::env::var(CHECKS_ENV)
        .ok()
        .map(|path| (CHECKS_ENV.into(), path));
    open_inbox_with_env(home, now, &env_path, process)
}

/// Keep the stored digest available even when its optional ownership registry cannot be read.
fn open_inbox_with_env(
    home: &Path,
    now: i64,
    env_path: &Path,
    process: Option<(String, String)>,
) -> Result<Vec<String>, String> {
    let store = Store::new(&home.join(".local/state/plangraph/oversight"));
    let mut lines = vec![runner_line(&store, &SystemClock, "local", None)];
    let config = crate::env::configured(env_path, process.clone())
        .or_else(|_| crate::env::load_accepted_lines(env_path, process))
        .and_then(|env| load_config(&env))
        .ok();
    let ownership = InboxOwnership::new(config.as_ref(), &[], &[]);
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

/// Join the local and collected role views without changing any finding IDs.
fn inbox_rows<'a>(
    local: &'a Inbox,
    remote: &'a [collect::RemoteInbox],
    role: &str,
    now: i64,
) -> Vec<&'a Finding> {
    local
        .list(role, now)
        .into_iter()
        .chain(remote.iter().flat_map(|report| {
            report
                .findings
                .iter()
                .filter(|row| row.check != "oversight.stale" && row.to.iter().any(|to| to == role))
        }))
        .collect()
}

const REGISTRY_OWNER: &str = "_oversight_registry_owner";

/// Attach optional registry metadata to the exported copy of an emitting host's row.
fn record_registry_owner(row: &mut Finding, config: Option<&Config>) {
    if let Some(evidence) = row.evidence.as_object_mut() {
        evidence.insert(
            REGISTRY_OWNER.into(),
            serde_json::json!(RegistryOwner::resolve(config, &row.check)),
        );
    }
}

struct InboxOwnership<'a> {
    local: Option<&'a Config>,
    fleet: BTreeMap<String, BTreeMap<String, RegistryOwner>>,
}

impl<'a> InboxOwnership<'a> {
    /// Accept a registry claim only from the collected host that owns the row's host label.
    fn new(
        local: Option<&'a Config>,
        targets: &[collect::Target],
        reports: &[collect::RemoteInbox],
    ) -> Self {
        let mut fleet = BTreeMap::<_, BTreeMap<_, _>>::new();
        for (target, report) in targets.iter().zip(reports) {
            for name in std::iter::once(&target.id).chain(&target.aliases) {
                let checks = fleet.entry(name.to_lowercase()).or_default();
                if report.line.starts_with("RUNNER OK ") {
                    for row in report.findings.iter().filter(|row| {
                        pg_worker_core::hosts::same_name(name, &row.host)
                            && row.evidence.get(REGISTRY_OWNER).is_some()
                    }) {
                        checks.insert(
                            row.check.clone(),
                            RegistryOwner::reported(&row.evidence[REGISTRY_OWNER]),
                        );
                    }
                }
            }
        }
        Self { local, fleet }
    }

    /// Use the emitter's registry, or indicate that its metadata was unavailable.
    fn for_row(&self, row: &Finding) -> RegistryOwner {
        match self.fleet.get(&row.host.to_lowercase()) {
            Some(checks) => checks
                .get(&row.check)
                .cloned()
                .unwrap_or(RegistryOwner::Unavailable),
            None => RegistryOwner::resolve(self.local, &row.check),
        }
    }
}

/// Render the human view without replacing any persisted finding or acknowledgment.
fn inbox_text(
    rows: Vec<&Finding>,
    ownership: &InboxOwnership<'_>,
    now: i64,
    open_only: bool,
    actionable: bool,
) -> Vec<String> {
    let mut lines = Vec::new();
    if ownership.local.is_none() {
        lines.push("OWNERSHIP unavailable for the local check registry".into());
    }
    for mut members in inbox::cause_groups(rows, open_only) {
        members.sort_unstable_by(|a, b| (a.last_seen, &a.id).cmp(&(b.last_seen, &b.id)));
        let incident = members
            .iter()
            .copied()
            .rev()
            .find_map(|row| inbox::incident_owner(&row.check, &row.evidence));
        members.retain(|row| inbox::visible(row, open_only, actionable));
        let Some(&row) = members.last() else {
            continue;
        };
        let (first, count, severity) = members.iter().fold(
            (row.first_seen, 0u64, row.severity),
            |(first, count, severity), member| {
                (
                    first.min(member.first_seen),
                    count.saturating_add(member.count),
                    severity.max(member.severity),
                )
            },
        );
        let age = now.saturating_sub(first.timestamp()).max(0);
        let mut line = format!(
            "{} {age} {} {} count={count} {}",
            severity.label(),
            row.id,
            row.check,
            row.status()
        );
        if row.is_open() {
            let registry = ownership.for_row(row);
            let (owner, mapped_item) = registry.fields();
            let item = match incident {
                Some(inbox::IncidentOwner::Current(item)) => item,
                Some(inbox::IncidentOwner::Unavailable) if mapped_item == "unassigned" => {
                    "unavailable"
                }
                _ => mapped_item,
            };
            let first = first.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true);
            let host = finding::one_line(&row.host, 160);
            let mut ids: Vec<_> = members.iter().map(|row| row.id.as_str()).collect();
            ids.sort_unstable();
            let ids = ids.join(",");
            line.push_str(&format!(
                " host={host} first={first} owner={owner} item={item} ids={ids}"
            ));
        }
        if row.check == checks::ready::ID {
            // Keep the landing prompt on its own line in both human views.
            lines.push(row.summary.clone());
            if row.is_open() {
                lines.push(format!("  {line}"));
            }
        } else {
            lines.push(format!("{line} {}", row.summary));
        }
    }
    lines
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
