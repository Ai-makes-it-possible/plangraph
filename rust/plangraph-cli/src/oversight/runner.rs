use super::checks::{self, Context, Observation};
use super::clock::{timestamp, Clock};
use super::config::{Check, Config, RUNNER_PERIOD};
use super::finding::{one_line, Finding, Severity, Signal};
use super::inbox::{
    incident_history, incident_owner, private_dirs, read_json, write_json, IncidentOwner, Reading,
    Store,
};
use super::probe::Probe;
use super::schedule::is_due;
use crate::atomic;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[cfg(test)]
#[path = "runner_coverage_tests.rs"]
mod coverage_tests;

#[cfg(test)]
#[path = "runner_checkpoint_tests.rs"]
mod checkpoint_tests;

const DELETION_COVERAGE_SECONDS: i64 = 86_400;
const INCIDENT_OWNERS: &str = "v1/snapshot?fmt=json&open=1&fields=state,incidents&blocks=items";

/// Verify historical incident keys against the group's opening and end notes on a live item.
fn refresh_incident_ownership(
    probe: &dyn Probe,
    check: &str,
    host: &str,
    observation: &mut Observation,
) {
    if observation.blind.is_some()
        || !observation
            .signals
            .iter()
            .any(|signal| incident_history(check, &signal.evidence).is_some())
    {
        return;
    }
    #[derive(Deserialize)]
    struct Item {
        key: String,
        state: String,
        incidents: Option<Vec<Incident>>,
    }
    #[derive(Deserialize)]
    struct Incident {
        text: String,
    }
    #[derive(Deserialize)]
    struct Snapshot {
        items: Vec<Item>,
    }
    let items = probe
        .keeper_view(INCIDENT_OWNERS, Duration::from_secs(5))
        .ok()
        .and_then(|body| serde_json::from_slice::<Snapshot>(&body).ok());
    let Some(items) = items else {
        observation.blind = Some("current incident ownership unavailable".into());
        return;
    };
    let open: BTreeMap<_, _> = items
        .items
        .iter()
        .filter(|item| !matches!(item.state.as_str(), "done" | "cancelled"))
        .map(|item| {
            (
                item.key.as_str(),
                item.incidents.as_deref().unwrap_or_default(),
            )
        })
        .collect();
    for signal in &mut observation.signals {
        if let Some(key) = incident_history(check, &signal.evidence) {
            // The detector uses the signal subject in the first line of both lifecycle notes.
            let opened = format!("Always failing {} on {host}:", signal.subject);
            let ended = format!("Always failing ended {} on {host}:", signal.subject);
            let owns_incident = open.get(key).is_some_and(|notes| {
                notes
                    .iter()
                    .rev()
                    .filter_map(|note| note.text.lines().next())
                    .find(|line| *line == opened || *line == ended)
                    == Some(opened.as_str())
            });
            signal.evidence["current_item"] = if owns_incident {
                json!(key)
            } else {
                Value::Null
            };
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
struct CheckState {
    last_run: Option<i64>,
    blind: i64,
    data: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    red_coverage: Option<RedCoverage>,
}

#[derive(Deserialize, Serialize)]
struct RedCoverage {
    last_red: i64,
    period: i64,
    covered_seconds: i64,
    unowned: bool,
}

impl RedCoverage {
    fn elapsed(&self, now: i64, period: i64) -> Option<i64> {
        let elapsed = now.checked_sub(self.last_red)?;
        (self.period == period && (0..=period.saturating_add(RUNNER_PERIOD)).contains(&elapsed))
            .then_some(elapsed)
    }

    /// Return whether a complete red observation has no current incident owner.
    fn qualifies(check: &Check, observation: &Observation) -> Option<bool> {
        if !observation.complete || observation.blind.is_some() {
            return None;
        }
        // An incident can still be awaiting recovery with zero failures in its current window.
        let has_red = observation
            .signals
            .iter()
            .any(|signal| signal.window_count != Some(0));
        if !has_red {
            return None;
        }
        observation
            .signals
            .iter()
            .try_fold(true, |unowned, signal| {
                match incident_owner(&check.id, &signal.evidence) {
                    Some(IncidentOwner::Unavailable) => None,
                    Some(IncidentOwner::Current(_)) => Some(false),
                    _ => Some(unowned),
                }
            })
    }

    /// Credit the interval between qualifying scheduled red samples.
    fn observe(
        previous: Option<&Self>,
        check: &Check,
        now: i64,
        observation: &Observation,
    ) -> Option<Self> {
        let unowned = Self::qualifies(check, observation)?;
        let covered_seconds = previous
            .and_then(|prior| {
                prior.elapsed(now, check.period).map(|elapsed| {
                    prior
                        .covered_seconds
                        .saturating_add(elapsed.min(check.period))
                })
            })
            .unwrap_or_default();
        Some(Self {
            last_red: now,
            period: check.period,
            covered_seconds,
            unowned,
        })
    }
}

impl CheckState {
    /// A diagnostic can disprove continuity without advancing the checkpoint's schedule.
    fn invalidate_forced_coverage(
        &mut self,
        check: &Check,
        now: i64,
        observation: Option<&Observation>,
    ) -> bool {
        let invalid = self.red_coverage.as_ref().is_some_and(|coverage| {
            coverage.elapsed(now, check.period).is_none()
                || self.last_run.is_some_and(|last| now < last)
                || observation.and_then(|observation| RedCoverage::qualifies(check, observation))
                    != Some(coverage.unowned)
        });
        if invalid {
            self.red_coverage = None;
        }
        invalid
    }

    fn deletion_candidate(&self, check: &Check, now: i64) -> Option<DeletionCandidate> {
        let coverage = self.red_coverage.as_ref()?;
        (coverage.unowned
            && check.ownership().is_none()
            && coverage.covered_seconds >= DELETION_COVERAGE_SECONDS
            && coverage.elapsed(now, check.period).is_some())
        .then(|| DeletionCandidate {
            check: check.id.clone(),
            covered_seconds: coverage.covered_seconds,
            last_red: coverage.last_red,
        })
    }
}

#[derive(Serialize)]
pub(super) struct DeletionCandidate {
    check: String,
    covered_seconds: i64,
    last_red: i64,
}

impl DeletionCandidate {
    pub fn line(&self, host: &str) -> String {
        format!(
            "DELETION-CANDIDATE {host} {} covered={}s last_red={}",
            self.check,
            self.covered_seconds,
            timestamp(self.last_red).to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        )
    }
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
    /// The previous scheduled pass's eligible checks, including checks that were not due.
    #[serde(default)]
    scheduled_checks: Option<BTreeSet<String>>,
    /// Checkpoints whose old red coverage cannot be reused until a replacement is saved.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pending_coverage_writes: BTreeSet<String>,
}

#[derive(Deserialize, Serialize)]
struct Evaluation {
    at: DateTime<Utc>,
    ok: bool,
}

/// Clear stopped coverage without discarding the evaluator's last observation or aborting other checks.
fn clear_inactive_coverage(path: &Path) -> Result<(), String> {
    if let Some(mut state) = read_json::<CheckState>(path)? {
        if state.red_coverage.take().is_some() {
            write_json(path, &state)?;
        }
    }
    Ok(())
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deletion_candidates: Vec<DeletionCandidate>,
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
    run_checks_with(
        clock, runtime, store, forced, timeout, write_json, write_json,
    )
}

fn run_checks_with(
    clock: &dyn Clock,
    runtime: Arc<Runtime>,
    store: &Store,
    forced: Option<&str>,
    timeout: Duration,
    write_checkpoint: impl Fn(&Path, &CheckState) -> Result<(), String>,
    write_heartbeat: impl Fn(&Path, &Heartbeat) -> Result<(), String>,
) -> Result<RunReport, String> {
    private_dirs(&store.root)?;
    // The half-hour service and independent watcher can be started on the same minute.
    let _runner_lock = atomic::lock_for(&store.root.join("runner"), timeout.saturating_mul(2))
        .map_err(|e| e.to_string())?;
    let now = clock.now();
    let at = timestamp(now);
    let began = Instant::now();
    let mut pending = BTreeMap::new();
    let mut deletion_candidates = Vec::new();
    if let Some(id) = forced {
        if !checks::CHECK_IDS.contains(&id) {
            return Err(format!("unknown scheduled check {id}"));
        }
    }
    // Measure the previous run under the runner lock, before this invocation can renew it.
    let heartbeat_path = store.root.join("heartbeat.json");
    let mut heartbeat: Heartbeat = read_json(&heartbeat_path)?.unwrap_or_default();
    let heartbeat_age = heartbeat.at.map(|at| now.saturating_sub(at.timestamp()));
    let state_dir = store.root.join("state");
    let eligible: BTreeSet<_> = runtime
        .config
        .check
        .iter()
        .filter(|check| check.period > 0 && check.applies(&runtime.roles))
        .map(|check| check.id.clone())
        .collect();
    let mut cleanup_errors = BTreeMap::new();
    let previous = if forced.is_none() {
        let previous = heartbeat.scheduled_checks.replace(eligible.clone());
        let inactive: BTreeSet<_> = runtime
            .config
            .check
            .iter()
            .map(|check| &check.id)
            .chain(heartbeat.checks.keys())
            .chain(previous.iter().flatten())
            .filter(|id| super::config::valid_id(id) && !eligible.contains(*id))
            .collect();
        for id in inactive {
            let path = state_dir.join(format!("{id}.json"));
            if let Err(error) = clear_inactive_coverage(&path) {
                let safe = one_line(&pg_worker_core::redact::redact(&error), 100);
                cleanup_errors.insert(
                    id.clone(),
                    format!("inactive checkpoint cleanup failed: {safe}"),
                );
            }
        }
        previous
    } else {
        None
    };
    let mut checkpoints = BTreeMap::new();
    let mut replaced_coverage = BTreeSet::new();
    for check in &runtime.config.check {
        if check.period == 0
            || !forced.map_or_else(|| eligible.contains(&check.id), |id| id == check.id)
        {
            continue;
        }
        let path = state_dir.join(format!("{}.json", check.id));
        let mut state: CheckState = read_json(&path)?.unwrap_or_default();
        let interrupted = previous
            .as_ref()
            .is_some_and(|ids| !ids.contains(&check.id));
        let due = forced.is_some() || is_due(clock, check, state.last_run);
        let reset = state.red_coverage.as_ref().is_some_and(|prior| {
            interrupted
                || heartbeat.pending_coverage_writes.contains(&check.id)
                || (!due && prior.period != check.period)
        });
        if state.red_coverage.is_some() && (reset || due) {
            replaced_coverage.insert(check.id.clone());
        }
        if reset {
            state.red_coverage = None;
        }
        if !due {
            if reset {
                checkpoints.insert(&check.id, (path, state));
            } else {
                deletion_candidates.extend(state.deletion_candidate(check, now));
            }
            continue;
        }
        pending.insert(&check.id, (check, path, state, reset, false));
    }

    // Fence old red coverage before any evaluator can observe a break. If the heartbeat
    // cannot carry the fence, save the coverage reset in the affected checkpoint itself.
    replaced_coverage.retain(|id| !heartbeat.pending_coverage_writes.contains(id));
    heartbeat
        .pending_coverage_writes
        .extend(replaced_coverage.iter().cloned());
    let fence_failed = !replaced_coverage.is_empty()
        && write_heartbeat(&heartbeat_path, &heartbeat)
            .inspect_err(|error| {
                checkpoint_error(
                    &mut cleanup_errors,
                    "heartbeat",
                    "coverage fence write failed",
                    error,
                );
            })
            .is_err();

    let (sender, receiver) = mpsc::channel();
    pending.retain(|id, (check, path, state, _, started)| {
        if fence_failed && replaced_coverage.contains(*id) {
            state.red_coverage = None;
            if let Err(error) = write_checkpoint(path, state) {
                checkpoint_error(
                    &mut cleanup_errors,
                    id,
                    "coverage reset write failed",
                    &error,
                );
                return false;
            }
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
                let mut observation = checks::evaluate(&context)?;
                refresh_incident_ownership(
                    context.probe,
                    &owns_check.id,
                    context.host,
                    &mut observation,
                );
                Ok(observation)
            }))
            .unwrap_or_else(|_| Err("evaluator panicked".into()));
            let _ = sender.send((owns_check.id, result));
        };
        *started = std::thread::Builder::new()
            .name("oversight-check".into())
            .spawn(task)
            .is_ok();
        true
    });
    drop(sender);
    let results = receive_results(receiver, began + timeout);
    let mut report = RunReport {
        at,
        host: runtime.host.clone(),
        checked: pending.len(),
        blind: 0,
        dropped: 0,
        deletion_candidates,
        elapsed_ms: 0,
        errors: cleanup_errors,
        not_checked: BTreeMap::new(),
        shadow: None,
        diagnostic: None,
        urgent: Vec::new(),
    };
    let default_blind = Check::meta_blind();
    let blind = blind_check(&runtime.config, &default_blind);
    store.edit(|inbox| {
        for (id, (check, path, mut prior, reset, started)) in pending {
            let result = results.get(id.as_str());
            let observation = result.and_then(|result| result.as_ref().ok());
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
                if prior.invalidate_forced_coverage(check, now, observation) || reset {
                    checkpoints.insert(id, (path, prior));
                } else {
                    heartbeat.pending_coverage_writes.remove(id);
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
                    let absent = checks::known_absences(id, &observation.data);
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
            if forced.is_none() {
                let previous = prior
                    .red_coverage
                    .as_ref()
                    .filter(|_| prior.last_run.is_none_or(|last| now >= last));
                prior.red_coverage = observation.and_then(|observation| {
                    RedCoverage::observe(previous, check, now, observation)
                });
                report
                    .deletion_candidates
                    .extend(prior.deletion_candidate(check, now));
            } else {
                prior.invalidate_forced_coverage(check, now, observation);
            }
            heartbeat.checks.insert(
                id.clone(),
                Evaluation {
                    at,
                    ok: reason.is_none(),
                },
            );
            prior.last_run = Some(now);
            checkpoints.insert(id, (path, prior));
        }
        // The diagnostic files no overflow finding and takes up no line to send.
        if forced == Some(checks::HOST_LOAD_ID) {
            return Ok(());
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
        Ok(())
    })?;
    for (id, (path, state)) in checkpoints {
        if let Err(error) = write_checkpoint(&path, &state) {
            checkpoint_error(&mut report.errors, id, "checkpoint write failed", &error);
            report
                .deletion_candidates
                .retain(|candidate| &candidate.check != id);
        } else {
            heartbeat.pending_coverage_writes.remove(id);
        }
    }
    report
        .deletion_candidates
        .sort_unstable_by(|a, b| a.check.cmp(&b.check));
    report.elapsed_ms = began.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    append_report(store, &report)?;
    heartbeat.at = Some(timestamp(clock.now()));
    heartbeat.host.clone_from(&runtime.host);
    heartbeat.runner_version = env!("CARGO_PKG_VERSION").into();
    write_heartbeat(&heartbeat_path, &heartbeat)?;
    Ok(report)
}

fn checkpoint_error(errors: &mut BTreeMap<String, String>, id: &str, action: &str, error: &str) {
    let safe = one_line(&pg_worker_core::redact::redact(error), 100);
    let message = format!("{action}: {safe}");
    eprintln!("OVERSIGHT {id}: {message}");
    errors
        .entry(id.into())
        .and_modify(|reason| {
            reason.push_str(". ");
            reason.push_str(&message);
        })
        .or_insert(message);
}

/// The check that evaluator and delivery failures are filed under.
pub(super) fn blind_check<'a>(config: &'a Config, default: &'a Check) -> &'a Check {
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

pub(super) fn reading<'a>(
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
