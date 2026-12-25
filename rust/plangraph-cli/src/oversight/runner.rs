use super::checks::{self, Context, Observation};
use super::clock::{timestamp, Clock};
use super::collect::notify_transitions;
use super::config::{Check, Config, RUNNER_PERIOD};
use super::finding::{one_line, Finding, Severity, Signal};
use super::inbox::{private_dirs, read_json, write_json, Reading, Store};
use super::probe::Probe;
use super::schedule::is_due;
use crate::atomic;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[derive(Default, Deserialize, Serialize)]
struct CheckState {
    last_run: Option<i64>,
    blind: i64,
    data: Value,
}

/// Read coverage evidence independently of the presence or severity of an inbox finding.
pub(super) fn feeder_comparison(store: &Store) -> Option<Value> {
    let path = store
        .root
        .join("state")
        .join(format!("{}.json", checks::feeder_shadow::ID));
    let state: CheckState = read_json(&path).ok()??;
    (!state.data.is_null()).then_some(state.data)
}

#[derive(Default, Deserialize, Serialize)]
struct Heartbeat {
    at: Option<DateTime<Utc>>,
    host: String,
    runner_version: String,
    checks: BTreeMap<String, Evaluation>,
}

#[derive(Deserialize, Serialize)]
struct Evaluation {
    at: DateTime<Utc>,
    ok: bool,
}

pub(super) struct Runtime {
    pub env: BTreeMap<String, String>,
    pub home: PathBuf,
    pub host: String,
    pub roles: BTreeSet<String>,
    pub config: Config,
    pub probe: Arc<dyn Probe>,
}

#[derive(Serialize)]
pub(super) struct RunReport {
    at: DateTime<Utc>,
    host: String,
    pub checked: usize,
    pub blind: usize,
    pub dropped: usize,
    elapsed_ms: u64,
    errors: BTreeMap<String, String>,
    /// Every name a check could not check; its finding line has room for the first two only.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    not_checked: BTreeMap<String, Value>,
    pub shadow: Option<Value>,
    /// The view of a forced read-only check.
    pub diagnostic: Option<Value>,
    #[serde(skip)]
    pub urgent: Vec<Finding>,
}

pub(super) fn run_checks(
    clock: &dyn Clock,
    runtime: Arc<Runtime>,
    store: &Store,
    forced: Option<&str>,
    timeout: Duration,
) -> Result<RunReport, String> {
    private_dirs(&store.root)?;
    // The half-hour service and independent watcher can be started on the same minute.
    let _runner_lock = atomic::lock_for(&store.root.join("runner"), timeout.saturating_mul(2))
        .map_err(|e| e.to_string())?;
    let now = clock.now();
    let at = timestamp(now);
    let began = Instant::now();
    let mut pending = BTreeMap::new();
    if let Some(id) = forced {
        if !checks::CHECK_IDS.contains(&id) {
            return Err(format!("unknown scheduled check {id}"));
        }
    }
    // Measure the previous run under the runner lock, before this invocation can renew it.
    let heartbeat_path = store.root.join("heartbeat.json");
    let mut heartbeat: Heartbeat = read_json(&heartbeat_path)?.unwrap_or_default();
    let heartbeat_age = heartbeat.at.map(|at| now.saturating_sub(at.timestamp()));
    let (sender, receiver) = mpsc::channel();
    for check in &runtime.config.check {
        if check.period == 0
            || !forced.map_or_else(|| check.applies(&runtime.roles), |id| id == check.id)
        {
            continue;
        }
        let path = store.root.join("state").join(format!("{}.json", check.id));
        let state: CheckState = read_json(&path)?.unwrap_or_default();
        if forced.is_none() && !is_due(clock, check, state.last_run) {
            continue;
        }
        let sender = sender.clone();
        let runtime = Arc::clone(&runtime);
        let owns_check = check.clone();
        let prior = state.data.clone();
        let task = move || {
            let context = Context {
                check: &owns_check,
                config: &runtime.config,
                probe: runtime.probe.as_ref(),
                home: &runtime.home,
                host: &runtime.host,
                roles: &runtime.roles,
                env: &runtime.env,
                prior,
                now,
                heartbeat_age,
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                checks::evaluate(&context)
            }))
            .unwrap_or_else(|_| Err("evaluator panicked".into()));
            let _ = sender.send((owns_check.id, result));
        };
        let spawn = std::thread::Builder::new()
            .name("oversight-check".into())
            .spawn(task);
        pending.insert(&check.id, (check, path, state, spawn.is_ok()));
    }
    drop(sender);
    let results = receive_results(receiver, began + timeout);
    let mut report = RunReport {
        at,
        host: runtime.host.clone(),
        checked: pending.len(),
        blind: 0,
        dropped: 0,
        elapsed_ms: 0,
        errors: BTreeMap::new(),
        not_checked: BTreeMap::new(),
        shadow: None,
        diagnostic: None,
        urgent: Vec::new(),
    };
    let default_blind = Check::meta_blind();
    let blind = blind_check(&runtime.config, &default_blind);
    let checkpoints = store.edit(|inbox| {
        let mut checkpoints = Vec::new();
        for (id, (check, path, mut prior, started)) in pending {
            let result = results.get(id.as_str());
            // A forced `host.load` is a diagnostic: it reads the scheduled baseline and changes
            // neither it, the schedule nor any finding.
            if forced.is_some() && id == checks::HOST_LOAD_ID {
                let failed = match result {
                    Some(Ok(observation)) => {
                        report.diagnostic = Some(observation.data["hosts"].clone());
                        observation.blind.clone()
                    }
                    Some(Err(error)) => Some(error.clone()),
                    None => Some("evaluator did not answer".into()),
                };
                if let Some(reason) = failed {
                    report.blind += 1;
                    let safe = one_line(&pg_worker_core::redact::redact(&reason), 150);
                    report.errors.insert(id.clone(), safe);
                }
                continue;
            }
            let reason;
            let mut new_state = None;
            match result {
                Some(Ok(observation)) => {
                    if id == checks::feeder_shadow::ID {
                        report.shadow = Some(observation.data.clone());
                    }
                    if let Some(names) = observation.data.get("not_checked") {
                        eprintln!("NOT-CHECKED {id} {names}");
                        report.not_checked.insert(id.clone(), names.clone());
                    }
                    let mut dropped = 0;
                    // A pass without signals still clears what it observed as absent.
                    let absent = match id.as_str() {
                        checks::feeder_shadow::ID => {
                            checks::feeder_shadow::known_absences(&observation.data)
                        }
                        "feeder.error" => checks::feeder_error_absences(&observation.data),
                        _ => Vec::new(),
                    };
                    if observation.complete || !observation.signals.is_empty() || !absent.is_empty()
                    {
                        let change = inbox.observe_with_known_absences(
                            &reading(&runtime.host, check, None, now, check.period),
                            observation.signals.clone(),
                            observation.complete,
                            &absent,
                        );
                        report.urgent.extend(change.urgent);
                        report.dropped += change.dropped;
                        dropped = change.dropped;
                    }
                    if dropped == 0 {
                        new_state = Some(observation.data.clone());
                    }
                    reason = observation.blind.as_deref();
                    if reason.is_none() {
                        prior.blind = 0;
                    }
                }
                Some(Err(error)) => reason = Some(error.as_str()),
                None if started => reason = Some("evaluator timed out"),
                None => reason = Some("evaluator could not start"),
            }
            let blind_signals = reason.map_or_else(Vec::new, |reason| {
                report.blind += 1;
                prior.blind = prior.blind.saturating_add(1);
                let safe = one_line(&pg_worker_core::redact::redact(reason), 150);
                report.errors.insert(id.clone(), safe.clone());
                let severity = if prior.blind >= blind.urgent {
                    Severity::Urgent
                } else {
                    Severity::Warn
                };
                let mut signal = Signal::new(id, severity, &format!("{id}: {safe}"));
                signal.evidence = json!({"check": id, "reason": safe, "consecutive": prior.blind});
                vec![signal]
            });
            let delta = inbox.observe(
                &reading(&runtime.host, blind, Some(id), now, check.period),
                blind_signals,
            );
            report.urgent.extend(delta.urgent);
            report.dropped += delta.dropped;
            if id == checks::feeder_shadow::ID && !matches!(result, Some(Ok(_))) {
                prior.data = Value::Null;
            }
            if let Some(data) = new_state {
                prior.data = data;
            }
            heartbeat.checks.insert(
                id.clone(),
                Evaluation {
                    at,
                    ok: reason.is_none(),
                },
            );
            prior.last_run = Some(now);
            checkpoints.push((path, prior));
        }
        // The diagnostic files no overflow finding and takes up no line to send.
        if forced == Some(checks::HOST_LOAD_ID) {
            return Ok(checkpoints);
        }
        let dropped = if report.dropped > 0 {
            vec![Signal::new(
                "",
                Severity::Warn,
                &format!("{} findings exceeded the per-run limit", report.dropped),
            )]
        } else {
            Vec::new()
        };
        let flood = inbox.observe(
            &Reading {
                host: &runtime.host,
                check: "oversight.flood",
                probe: None,
                dedup: "<check>:<host>",
                to: &["overseer".into()],
                now,
                period: RUNNER_PERIOD,
                clear_after: 3,
            },
            dropped,
        );
        report.urgent.extend(flood.urgent);
        // Due from here on, in the same write as the findings; then what earlier runs left due.
        inbox.owe(&report.urgent);
        let left = inbox.still_owed(&runtime.host, &report.urgent);
        report.urgent.extend(left);
        Ok(checkpoints)
    })?;
    for (path, state) in checkpoints {
        write_json(&path, &state)?;
    }
    report.elapsed_ms = began.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    append_report(store, &report)?;
    heartbeat.at = Some(timestamp(clock.now()));
    heartbeat.host.clone_from(&runtime.host);
    heartbeat.runner_version = env!("CARGO_PKG_VERSION").into();
    write_json(&heartbeat_path, &heartbeat)?;
    Ok(report)
}

/// Hand over the urgent lines of a run, one recipient after the other, and record each line as
/// soon as its last recipient has it. A run that ends or cannot write before that record leaves
/// it due: a line may go out twice, never not at all. The return is the writes that failed.
pub(super) fn deliver(
    store: &Store,
    urgent: &[Finding],
    mut send: impl FnMut(&str, &str) -> Result<(), String>,
) -> Vec<String> {
    let recipients: BTreeSet<&String> = urgent.iter().flat_map(|line| &line.to).collect();
    let mut failed = BTreeSet::new();
    let mut unrecorded = Vec::new();
    for role in recipients {
        let own: Vec<_> = urgent
            .iter()
            .filter(|line| line.to.contains(role))
            .map(|line| Finding {
                to: vec![role.clone()],
                ..line.clone()
            })
            .collect();
        for (id, reason) in notify_transitions(&own, &mut send) {
            eprintln!("NOTIFY-FAILED {id} {reason}");
            failed.insert(id);
        }
        let handed: Vec<_> = urgent
            .iter()
            .filter(|line| !failed.contains(&line.id))
            .filter(|line| line.to.iter().max() == Some(role))
            .collect();
        if handed.is_empty() {
            continue;
        }
        let written = store.edit(|inbox| {
            handed.iter().for_each(|line| inbox.handed_over(line));
            Ok(())
        });
        if let Err(error) = written {
            unrecorded.push(format!("{role}: {error}"));
        }
    }
    unrecorded
}

/// File the receipts a delivery could not write as a finding of the run; one without any clears it.
pub(super) fn record_unrecorded(
    store: &Store,
    runtime: &Runtime,
    now: i64,
    unrecorded: &[String],
) -> Result<(), String> {
    let default = Check::meta_blind();
    let blind = blind_check(&runtime.config, &default);
    let signals = unrecorded.first().map(|first| {
        let count = unrecorded.len();
        let text = format!("oversight delivery: {count} receipt writes failed, {first}");
        Signal::new("delivery", Severity::Warn, &one_line(&text, 150))
    });
    store.edit(|inbox| {
        let period = RUNNER_PERIOD;
        let reading = reading(&runtime.host, blind, Some("delivery"), now, period);
        let change = inbox.observe(&reading, signals.into_iter().collect());
        // The next run sends it: this one's delivery is over.
        inbox.owe(&change.urgent);
        Ok(())
    })
}

/// The check that evaluator and delivery failures are filed under.
fn blind_check<'a>(config: &'a Config, default: &'a Check) -> &'a Check {
    let found = config.check.iter().find(|row| row.id == "oversight.blind");
    found.unwrap_or(default)
}

fn receive_results(
    receiver: mpsc::Receiver<(String, Result<Observation, String>)>,
    deadline: Instant,
) -> BTreeMap<String, Result<Observation, String>> {
    let mut results = BTreeMap::new();
    while let Ok((id, result)) =
        receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        results.insert(id, result);
    }
    results
}

fn reading<'a>(
    host: &'a str,
    check: &'a Check,
    probe: Option<&'a str>,
    now: i64,
    period: i64,
) -> Reading<'a> {
    Reading {
        host,
        check: &check.id,
        probe,
        dedup: &check.dedup,
        to: &check.to,
        now,
        period,
        clear_after: check.clear_after,
    }
}

fn append_report(store: &Store, report: &RunReport) -> Result<(), String> {
    let mut data = serde_json::to_vec(report).map_err(|e| e.to_string())?;
    data.push(b'\n');
    let path = store.root.join("runs.jsonl");
    atomic::regular(&path).map_err(|e| e.to_string())?;
    let mut options = std::fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .and_then(|mut file| file.write_all(&data))
        .map_err(|e| e.to_string())
}

/// The runner line of this host: `named` when it has an identity, else the last run's label.
pub(super) fn runner_line(
    store: &Store,
    clock: &dyn Clock,
    fallback_host: &str,
    named: Option<&str>,
) -> String {
    let heartbeat: Option<Heartbeat> = read_json(&store.root.join("heartbeat.json")).ok().flatten();
    let label = heartbeat
        .as_ref()
        .map_or(fallback_host, |heartbeat| heartbeat.host.as_str());
    let host = named.unwrap_or(label);
    match heartbeat.as_ref().and_then(|heartbeat| heartbeat.at) {
        Some(at) => {
            let age = clock.now().saturating_sub(at.timestamp());
            let state = if checks::heartbeat_is_stale(Some(age)) {
                "STALE"
            } else {
                "OK"
            };
            format!("RUNNER {state} {host} {age}s")
        }
        None => format!("RUNNER STALE {host} unknown"),
    }
}
