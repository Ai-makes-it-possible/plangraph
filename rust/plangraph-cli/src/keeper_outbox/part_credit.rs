//! Versioned per-item requests and matching durable receipts for split review.
use super::{
    transport::{queue_path, Transport},
    Queue,
};
use pg_worker_core::{
    lane_delete::valid_sha,
    review_split::{part_delivery_id, REQUIRED_LEGS, REQUIRED_SEATS},
    run::record::{normalize_item_key, valid_item_key, valid_run_id},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read},
    path::Path,
};

pub(crate) const VERB: &str = "part_review_reconcile";
const LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub version: u8,
    pub key: String,
    pub epoch: u64,
    pub round: u64,
    pub head: String,
    pub manifest_digest: String,
    pub roster_digest: String,
    pub membership_digest: String,
    pub families: Vec<Family>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Family {
    pub family: String,
    pub verdict: Verdict,
    pub findings: Vec<Finding>,
    pub findings_digest: String,
    pub delivery_id: String,
    pub source_run_ids: Vec<String>,
    pub source_proofs: Vec<Source>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum Verdict {
    Pass,
    Fail,
    RequestChanges,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Finding {
    pub severity: Severity,
    pub path: String,
    pub line: u64,
    pub description: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum Severity {
    High,
    Med,
    Low,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Source {
    pub run_id: String,
    pub attempt_id: u64,
    pub record_digest: String,
    pub delivery_digest: String,
}

pub(crate) use pg_worker_core::review_split::digest;

/// Validate a lowercase SHA-256 identifier used as a delivery identity.
pub(crate) fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Request {
    /// Validate structure and deterministic identities before enqueueing or resolving proof.
    pub(crate) fn validate(&self) -> io::Result<()> {
        if self.version != 1
            || !valid_item_key(&self.key)
            || normalize_item_key(&self.key) != self.key
            || !valid_sha(&self.head)
            || self.head.bytes().any(|b| b.is_ascii_uppercase())
            || ![
                &self.manifest_digest,
                &self.membership_digest,
                &self.roster_digest,
            ]
            .iter()
            .all(|d| valid_digest(d))
            || !(REQUIRED_SEATS..=REQUIRED_LEGS.len()).contains(&self.families.len())
            || self
                .families
                .windows(2)
                .any(|pair| pair[0].family >= pair[1].family)
        {
            return Err(io::Error::other("invalid reconciliation binding"));
        }
        let mut runs = BTreeSet::new();
        for family in &self.families {
            if !REQUIRED_LEGS.iter().any(|leg| leg.family == family.family)
                || family.delivery_id != self.delivery_id(&family.family)
                || family.findings_digest != digest(&serde_json::to_vec(&family.findings)?)
                || !family.valid_findings()
                || family.source_proofs.is_empty()
                || family.source_proofs.len() > 256
                || !family
                    .source_proofs
                    .iter()
                    .map(|source| &source.run_id)
                    .eq(&family.source_run_ids)
                || family
                    .source_run_ids
                    .windows(2)
                    .any(|pair| pair[0] >= pair[1])
                || !family.source_proofs.iter().all(|source| {
                    source.attempt_id > 0
                        && valid_run_id(&source.run_id)
                        && runs.insert(&source.run_id)
                        && valid_digest(&source.record_digest)
                        && valid_digest(&source.delivery_digest)
                })
            {
                return Err(io::Error::other("invalid reconciliation family proof"));
            }
        }
        Ok(())
    }

    /// Derive family delivery identity independently of the request and source run bytes.
    fn delivery_id(&self, family: &str) -> String {
        part_delivery_id(&self.key, self.epoch, self.round, &self.head, family)
    }

    /// Return the per-item receipt identity shared by all required families.
    pub(crate) fn receipt_id(&self) -> String {
        format!("part-review:{}", self.delivery_id(""))
    }

    /// Reconcile a proved change request before considering any passing rows.
    pub(crate) fn negative(&self) -> bool {
        self.families
            .iter()
            .any(|family| family.verdict != Verdict::Pass)
    }

    /// Verify every response row before settling a durable queue entry.
    pub(crate) fn check_receipt(&self, receipt: &Value) -> io::Result<()> {
        let matching = receipt["families"].as_array().is_some_and(|rows| {
            rows.len() == self.families.len()
                && rows.iter().zip(&self.families).all(|(row, family)| {
                    row["family"] == family.family
                        && row["delivery_id"] == family.delivery_id
                        && row["source_run_ids"] == json!(family.source_run_ids)
                        && row["disposition"]
                            == if family.verdict != Verdict::Pass {
                                "changes_requested"
                            } else if self.negative() {
                                "recorded"
                            } else {
                                "passed"
                            }
                })
        });
        let acceptance = receipt.get("head_acceptance");
        let valid_acceptance = if self.negative() {
            acceptance.is_some_and(Value::is_null)
        } else {
            let runs: BTreeSet<_> = self
                .families
                .iter()
                .flat_map(|family| &family.source_run_ids)
                .collect();
            acceptance.is_some_and(|value| {
                value["head"] == self.head
                    && value["accepted_at"].is_number()
                    && value["seat_runs"] == json!(runs)
            })
        };
        if receipt["version"] != 1
            || receipt["key"] != self.key
            || receipt["epoch"] != self.epoch
            || receipt["round"] != self.round
            || receipt["head"] != self.head
            || !matching
            || !valid_acceptance
        {
            return Err(io::Error::other(
                "keeper did not return a matching part reconciliation receipt",
            ));
        }
        Ok(())
    }
}

impl Family {
    /// Require scoped locations for typed findings and a blocking finding for dissent.
    fn valid_findings(&self) -> bool {
        use pg_worker_core::review_split::{MAX_PART_FINDINGS, MAX_PART_FINDING_DESCRIPTION};
        let blocking = self
            .findings
            .iter()
            .any(|finding| finding.severity != Severity::Low);
        blocking == (self.verdict != Verdict::Pass)
            && self.findings.len() <= MAX_PART_FINDINGS
            && self.findings.iter().all(|finding| {
                pg_worker_core::review_split::valid_diff_path(&finding.path)
                    && finding.line > 0
                    && !finding.description.trim().is_empty()
                    && finding.description.len() <= MAX_PART_FINDING_DESCRIPTION
            })
    }
}

/// Read a regular evidence file within the delivery size limit.
fn bounded(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other(
                "part reconciliation evidence is a reparse point",
            ));
        }
    }
    if !metadata.is_file() {
        return Err(io::Error::other(
            "part reconciliation evidence is not a file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other("part reconciliation bundle is too large"));
    }
    Ok(bytes)
}

/// Read requests and require the complete original generation for live delivery.
fn bundle(path: &Path, live: bool) -> io::Result<Vec<Request>> {
    let bytes = bounded(&path.join("requests.json"), LIMIT)?;
    let requests: Vec<Request> = serde_json::from_slice(&bytes)?;
    if live {
        let full = bounded(&path.join("full.json"), LIMIT * 8)?;
        let compact: Value =
            serde_json::from_slice(&bounded(&path.join("compact.json"), 16 * 1024)?)?;
        let proof: Value = serde_json::from_slice(&full)?;
        if compact["version"] != 1
            || compact["locator"] != "full.json"
            || compact["digest"] != digest(&full)
            || !compact["key"].as_str().is_some_and(valid_digest)
            || path.file_name().and_then(|name| name.to_str()) != compact["key"].as_str()
            || proof["version"] != 1
            || proof["key"] != compact["key"]
            || !generation::matches(&proof, &requests)?
            || serde_json::from_value::<Vec<Request>>(proof["requests"].clone())? != requests
        {
            return Err(io::Error::other(
                "part review generation is incomplete or differs from the request",
            ));
        }
    }
    let mut keys = BTreeSet::new();
    for request in &requests {
        request.validate()?;
        if !keys.insert(request.receipt_id()) {
            return Err(io::Error::other("duplicate part reconciliation binding"));
        }
    }
    if requests.is_empty() {
        return Err(io::Error::other("part reconciliation bundle is empty"));
    }
    Ok(requests)
}

/// Validate immutable requests before opening the dedicated queue or contacting Keeper.
pub(super) fn execute(args: &[String]) -> io::Result<Value> {
    let (url, directory, dry_run) = match args {
        [url, dir] => (url, dir, false),
        [url, flag, dir] if flag == "--dry-run" => (url, dir, true),
        [url, dir, flag] if flag == "--dry-run" => (url, dir, true),
        _ => {
            return Err(io::Error::other(
                "usage: keeper-outbox part-credit URL BUNDLE_DIR [--dry-run]",
            ))
        }
    };
    let requests = bundle(Path::new(directory), !dry_run)?;
    if dry_run {
        return Ok(json!({"dry_run":true,"requests":requests.len()}));
    }
    let token = dispatcher_credential()?;
    let url = url.trim_end_matches('/');
    let fingerprint = digest(&serde_json::to_vec(&(VERB, url, token.trim()))?);
    let mut path = queue_path(&fingerprint)?.into_os_string();
    path.push(".part-credit");
    let queue = Queue::open_bound(Path::new(&path), &fingerprint)?;
    let ids = queue.enqueue_parts(requests)?;
    let transport = Transport::new(url, token.trim());
    let mut results = Vec::new();
    for id in ids {
        match queue.deliver_part(&id, |entry| transport.send_part(entry)) {
            Ok(outcome) => results.push(outcome),
            Err(error) => results.push(json!({"id":id,"result":"pending","msg":error.to_string()})),
        }
    }
    Ok(Value::Array(results))
}

/// Resolve the current exact item binding before starting any review seats.
pub(super) fn context(args: &[String]) -> io::Result<Value> {
    let [url, key] = args else {
        return Err(io::Error::other(
            "usage: keeper-outbox part-credit-context URL KEY",
        ));
    };
    let token = dispatcher_credential()?;
    let binding = Transport::new(url, token.trim()).part_context(key)?;
    if binding["key"] != key.as_str()
        || binding["epoch"].as_u64().is_none()
        || binding["round"].as_u64().is_none()
        || !binding["head"].as_str().is_some_and(valid_sha)
    {
        return Err(io::Error::other(
            "keeper returned an invalid part review binding",
        ));
    }
    Ok(binding)
}

/// Apply descriptor checks only to the supervisor's explicit dispatcher selection.
fn dispatcher_credential() -> io::Result<String> {
    let path = std::env::var_os("PG_TOKEN_FILE")
        .ok_or_else(|| io::Error::other("PG_TOKEN_FILE is not set"))?;
    #[cfg(unix)]
    if let Some(selected) = std::env::var_os(pg_worker_core::review_split::DISPATCHER_FILE_ID_ENV) {
        use pg_worker_core::{
            review_split::DISPATCHER_CREDENTIAL_ERROR, run::private_credential::PrivateCredential,
        };
        return PrivateCredential::open(Path::new(&path))
            .filter(|file| selected == file.identity())
            .and_then(PrivateCredential::read_text)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::PermissionDenied, DISPATCHER_CREDENTIAL_ERROR)
            });
    }
    fs::read_to_string(path)
}

#[path = "part_credit_generation.rs"]
mod generation;

#[path = "part_credit_queue.rs"]
mod part_queue;
