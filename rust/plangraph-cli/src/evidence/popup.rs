//! Verify a reproduced Python fault and the replay of its triggering workload.

use super::{bundle_file, popup_comparison, Window, POPUP_SCHEMA};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Deserialize)]
struct Manifest {
    baseline: Observation,
    replay: Observation,
    popups: Vec<Popup>,
    dumps: Vec<Dump>,
    ancestry: Vec<Ancestry>,
    change: Change,
}

#[derive(Deserialize, Serialize)]
struct Observation {
    workload: Workload,
    window: Window,
    invocations: u64,
    completed: bool,
    observation_complete: bool,
    collection_evidence_id: Option<String>,
    matching_popups: u64,
}

#[derive(Deserialize, Serialize, PartialEq)]
struct Workload {
    id: String,
    version: String,
    argv_sha256: String,
}

#[derive(Deserialize, Serialize)]
struct Change {
    configuration_id: String,
    rollback_verification_id: String,
}

#[derive(Deserialize, PartialEq, Eq, Hash)]
struct ProcessKey {
    pid: u32,
    started_at: DateTime<Utc>,
}

#[derive(Deserialize)]
struct Fault {
    process: ProcessKey,
    at: DateTime<Utc>,
    image: String,
    module: String,
    exception_code: u32,
}

#[derive(Deserialize)]
struct Popup {
    fault: Fault,
    invocation: Window,
    evidence_id: String,
    service: Service,
}

#[derive(Deserialize)]
struct Dump {
    fault: Fault,
    evidence_id: String,
}

#[derive(Deserialize, Serialize)]
struct Service {
    outcome: ServiceOutcome,
    evidence_id: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ServiceOutcome {
    RepeatedTargeting,
    NormalTeardown,
    NoRepeatedTargeting,
}

#[derive(Deserialize)]
struct Ancestry {
    evidence_id: String,
    complete: bool,
    chain: Vec<Ancestor>,
}

#[derive(Deserialize)]
struct Ancestor {
    process: ProcessKey,
    image: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    ended_at: Option<DateTime<Utc>>,
    role: Role,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Role {
    OpencodeServe,
    Other,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Section<T> {
    Verified {
        #[serde(flatten)]
        evidence: T,
    },
    Pending {
        reason: &'static str,
    },
}

impl<T> From<Result<T, &'static str>> for Section<T> {
    /// Give a validated section or an actionable pending code to the caller.
    fn from(result: Result<T, &'static str>) -> Self {
        match result {
            Ok(evidence) => Self::Verified { evidence },
            Err(reason) => Self::Pending { reason },
        }
    }
}

/// Print one receipt and require both independent sections for a successful exit.
pub(super) fn run(root: &Path) -> i32 {
    let manifest = bundle_file(root, "manifest.json");
    let bytes = manifest
        .as_deref()
        .ok_or("manifest_unreadable")
        .and_then(check_schema);
    let workload = bytes.and_then(workload_receipt);
    let comparison = bytes.and_then(|bytes| popup_comparison(root, bytes));
    let exit = i32::from(workload.is_err() || comparison.is_err());
    let receipt = json!({
        "schema": POPUP_SCHEMA,
        "workload": Section::from(workload),
        "comparison": Section::from(comparison),
    });
    println!("{receipt}");
    exit
}

/// Validate the common envelope before interpreting its independent evidence.
fn check_schema(bytes: &[u8]) -> Result<&[u8], &'static str> {
    #[derive(Deserialize)]
    struct Envelope {
        schema: u32,
    }
    let Envelope { schema } = serde_json::from_slice(bytes).map_err(|_| "manifest_schema")?;
    (schema == POPUP_SCHEMA)
        .then_some(bytes)
        .ok_or("manifest_schema")
}

/// Require a correlated triggering workload and a completed, comparable replay.
fn workload_receipt(bytes: &[u8]) -> Result<Value, &'static str> {
    let manifest: Manifest = serde_json::from_slice(bytes).map_err(|_| "workload_schema")?;
    let (baseline, replay) = (&manifest.baseline, &manifest.replay);
    let change = &manifest.change;
    if baseline.workload != replay.workload || !baseline.workload.valid() {
        return Err("workload_mismatch");
    }
    if !baseline.collection_confirmed() || !replay.collection_confirmed() {
        return Err("collection_coverage");
    }
    if replay.matching_popups != 0 {
        return Err("recurrence");
    }
    let baseline_duration = baseline.window.utc_duration().ok_or("replay_coverage")?;
    let replay_duration = replay.window.utc_duration().ok_or("replay_coverage")?;
    if replay.window.start < baseline.window.end
        || replay_duration < baseline_duration
        || baseline.invocations == 0
        || replay.invocations < baseline.invocations
        || !replay.completed
    {
        return Err("replay_coverage");
    }
    if change.configuration_id.trim().is_empty()
        || change.rollback_verification_id.trim().is_empty()
    {
        return Err("missing_rollback");
    }
    let faults = manifest.correlate_faults()?;
    Ok(json!({"baseline":baseline,"replay":replay,"change":change,"faults":faults}))
}

impl Workload {
    /// Check the script identity, version and exact SHA-256 argv fingerprint.
    fn valid(&self) -> bool {
        let fingerprint = self.argv_sha256.as_bytes();
        !self.id.trim().is_empty()
            && !self.version.trim().is_empty()
            && fingerprint.len() == 64
            && fingerprint.iter().all(u8::is_ascii_hexdigit)
    }
}

impl Observation {
    /// Require complete observation and evidence of continuous collection.
    fn collection_confirmed(&self) -> bool {
        let evidence_id = self.collection_evidence_id.as_deref().unwrap_or_default();
        self.observation_complete && !evidence_id.trim().is_empty()
    }
}

impl Manifest {
    /// Join all counted popups to unique dump and ancestry evidence for the same process instance.
    fn correlate_faults(&self) -> Result<Vec<Value>, &'static str> {
        if self.popups.is_empty() || self.popups.len() as u64 != self.baseline.matching_popups {
            return Err("trigger_correlation");
        }
        let mut seen = HashSet::new();
        self.popups.iter().map(|popup| {
            let fault = &popup.fault;
            if !seen.insert(&fault.process) || !popup.matches_invocation(&self.baseline.window) {
                return Err("trigger_correlation");
            }
            let dump = unique(self.dumps.iter().filter(|dump| dump.fault.process == fault.process))
                .filter(|dump| !dump.evidence_id.trim().is_empty() && fault.matches(&dump.fault))
                .ok_or("dump_correlation")?;
            let ancestry = unique(self.ancestry.iter().filter(|row| {
                row.chain.first().is_some_and(|leaf| leaf.process == fault.process)
            })).ok_or("ancestry_correlation")?;
            let opencode_serve = ancestry.opencode_serve_ancestor(fault).ok_or("ancestry_correlation")?;
            if popup.service.evidence_id.trim().is_empty() {
                return Err("service_correlation");
            }
            Ok(json!({
                "at":fault.at,"module":fault.module,"exception_code":fault.exception_code,
                "popup_evidence_id":popup.evidence_id,"dump_evidence_id":dump.evidence_id,
                "ancestry_evidence_id":ancestry.evidence_id,"opencode_serve_ancestor":opencode_serve,
                "service":popup.service,"invocation":popup.invocation,
            }))
        }).collect()
    }
}

impl Popup {
    /// Tie a Python fault to an observed invocation inside the baseline window.
    fn matches_invocation(&self, baseline: &Window) -> bool {
        let fault = &self.fault;
        self.invocation.utc_duration().is_some()
            && baseline.start <= self.invocation.start
            && self.invocation.end <= baseline.end
            && self.invocation.start.to_utc() <= fault.at
            && fault.at <= self.invocation.end.to_utc()
            && python_image(&fault.image)
            && !fault.module.trim().is_empty()
            && !fault.module.contains(['/', '\\', ':'])
            && fault.exception_code != 0
            && !self.evidence_id.trim().is_empty()
    }
}

impl Fault {
    /// Compare normalized fault timestamps and Windows image/module names across evidence sources.
    fn matches(&self, dump: &Self) -> bool {
        self.at == dump.at
            && self.exception_code == dump.exception_code
            && self.image.eq_ignore_ascii_case(&dump.image)
            && self.module.eq_ignore_ascii_case(&dump.module)
    }
}

impl Ancestry {
    /// Validate the attested parent chain and report whether it includes OpenCode serve.
    fn opencode_serve_ancestor(&self, fault: &Fault) -> Option<bool> {
        let (leaf, parents) = self.chain.split_first()?;
        if !self.complete
            || self.evidence_id.trim().is_empty()
            || !leaf.image.eq_ignore_ascii_case(&fault.image)
            || leaf.role != Role::Other
        {
            return None;
        }
        let mut relevant_at = fault.at;
        let mut newer_starts = HashMap::new();
        for node in &self.chain {
            let process = &node.process;
            let newer = newer_starts.insert(process.pid, process.started_at);
            if process.pid == 0
                || node.image.trim().is_empty()
                || relevant_at < process.started_at
                || node.ended_at.is_some_and(|end| end < relevant_at)
                || newer.is_some_and(|start| node.ended_at.is_none_or(|end| end >= start))
            {
                return None;
            }
            relevant_at = process.started_at;
        }
        Some(parents.iter().any(|node| node.role == Role::OpencodeServe))
    }
}

/// Accept Python console and windowed executable basenames with optional numeric versions.
fn python_image(image: &str) -> bool {
    let lower = image.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or_default();
    let Some(version) = stem.strip_prefix("python") else {
        return false;
    };
    let version = version.strip_suffix('w').unwrap_or(version);
    let numeric = |part: &str| !part.is_empty() && part.as_bytes().iter().all(u8::is_ascii_digit);
    version.is_empty() || version.split('.').all(numeric)
}

/// Require exactly one source record for a correlated process.
fn unique<T>(mut matches: impl Iterator<Item = T>) -> Option<T> {
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}
