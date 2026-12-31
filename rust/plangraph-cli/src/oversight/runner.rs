use super::checks::{self, Context, Observation};
use super::clock::{timestamp, Clock};
use super::config::{Check, Config, RUNNER_PERIOD};
use super::finding::{one_line, Finding, Severity, Signal};
use super::inbox::{
    incident_owner, private_dirs, read_json, write_json, IncidentOwner, Reading, Store,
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

mod publication;
mod scheduled;

type Pending<'a> = BTreeMap<&'a String, (&'a Check, PathBuf, CheckState, bool, bool)>;
type Checkpoints<'a> = BTreeMap<&'a String, (PathBuf, CheckState)>;

#[cfg(test)]
#[path = "runner_coverage_tests.rs"]
mod coverage_tests;

#[cfg(test)]
#[path = "runner_checkpoint_tests.rs"]
mod checkpoint_tests;

const DELETION_COVERAGE_SECONDS: i64 = 86_400;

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

pub(super) fn recorded_host(store: &Store) -> Option<String> {
    let heartbeat: Heartbeat = read_json(&store.root.join("heartbeat.json")).ok()??;
    (!heartbeat.host.is_empty()).then_some(heartbeat.host)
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
    scheduled::run_checks_evaluating(
        clock,
        runtime,
        store,
        forced,
        timeout,
        (write_checkpoint, write_heartbeat),
        Arc::new(checks::evaluate),
    )
}

type Evaluator = dyn Fn(&Context<'_>) -> Result<Observation, String> + Send + Sync;

#[cfg(test)]
pub(super) fn run_test_detector(
    clock: &dyn Clock,
    runtime: Arc<Runtime>,
    store: &Store,
    timeout: Duration,
    fail_coverage_writes: bool,
    evaluate: Arc<Evaluator>,
) -> Result<RunReport, String> {
    let first = std::cell::Cell::new(true);
    let marker_blocked = store
        .root
        .join("state/checks.always-failing.coverage-break")
        .is_dir();
    scheduled::run_checks_evaluating(
        clock,
        runtime,
        store,
        None,
        timeout,
        (
            |path: &Path, state: &CheckState| {
                if fail_coverage_writes {
                    Err("fixture checkpoint write failed".into())
                } else {
                    write_json(path, state)
                }
            },
            |path: &Path, state: &Heartbeat| {
                if fail_coverage_writes && (first.replace(false) || marker_blocked) {
                    Err("fixture heartbeat fence failed".into())
                } else {
                    write_json(path, state)
                }
            },
        ),
        evaluate,
    )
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

/// Whether the newest ledger line shows a run that could not save this check's coverage after
/// its last red sample. A run with no durable checkpoint cannot be told from a missed one, so
/// both start the coverage again; only a deletion candidate depends on unbroken coverage.
fn ledger_broke_coverage(store: &Store, id: &str, last_red: i64) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    const TAIL: u64 = 1 << 20;
    let Ok(mut file) = std::fs::File::open(store.root.join("runs.jsonl")) else {
        return false;
    };
    let Ok(length) = file.metadata().map(|meta| meta.len()) else {
        return true;
    };
    let mut bytes = Vec::new();
    if file
        .seek(SeekFrom::Start(length.saturating_sub(TAIL)))
        .is_err()
        || file.read_to_end(&mut bytes).is_err()
    {
        return true;
    }
    let text = String::from_utf8_lossy(&bytes);
    let Some(line) = text.lines().rev().find(|line| !line.trim().is_empty()) else {
        return false;
    };
    let Ok(report) = serde_json::from_str::<Value>(line) else {
        return true;
    };
    let at = report["at"]
        .as_str()
        .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
        .map(|at| at.timestamp());
    at.is_none_or(|at| at > last_red) && report["errors"].get(id).is_some()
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
