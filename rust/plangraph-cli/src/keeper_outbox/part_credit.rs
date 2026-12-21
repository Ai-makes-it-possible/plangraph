//! Versioned per-item requests and matching durable receipts for split review.
use super::{
    transport::{queue_path, Transport},
    Entry, Queue,
};
use pg_worker_core::{
    lane_delete::valid_sha,
    review_split::{REQUIRED_LEGS, REQUIRED_SEATS},
    run::record::{normalize_item_key, valid_item_key, valid_run_id},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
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

/// Hash the canonical serialized request or the exact bytes read from protected storage.
pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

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
        let mut hash = Sha256::new();
        for value in [
            self.key.as_str(),
            &self.epoch.to_string(),
            &self.round.to_string(),
            &self.head,
            family,
        ] {
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value.as_bytes());
        }
        format!("{:x}", hash.finalize())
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
        let blocking = self
            .findings
            .iter()
            .any(|finding| finding.severity != Severity::Low);
        blocking == (self.verdict != Verdict::Pass)
            && self.findings.len() <= 256
            && self.findings.iter().all(|finding| {
                pg_worker_core::review_split::valid_diff_path(&finding.path)
                    && finding.line > 0
                    && !finding.description.trim().is_empty()
                    && finding.description.len() <= 8192
            })
    }
}

/// Read a regular evidence file within the delivery size limit.
fn bounded(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    crate::atomic::regular(path)?;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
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
    let token_path = std::env::var_os("PG_TOKEN_FILE")
        .ok_or_else(|| io::Error::other("PG_TOKEN_FILE is not set"))?;
    let token = fs::read_to_string(token_path)?;
    let url = url.trim_end_matches('/');
    let fingerprint = digest(&serde_json::to_vec(&(VERB, url, token.trim()))?);
    let mut path = queue_path(&fingerprint)?.into_os_string();
    path.push(".part-credit");
    let queue = Queue::open_bound(Path::new(&path), &fingerprint)?;
    for request in requests {
        queue.enqueue_part(request)?;
    }
    let transport = Transport::new(url, token.trim());
    queue
        .drain(None, |_| Ok(None), |entry| transport.send_part(entry))
        .map(Value::Array)
}

/// Resolve the current exact item binding before starting any review seats.
pub(super) fn context(args: &[String]) -> io::Result<Value> {
    let [url, key] = args else {
        return Err(io::Error::other(
            "usage: keeper-outbox part-credit-context URL KEY",
        ));
    };
    let token = fs::read_to_string(
        std::env::var_os("PG_TOKEN_FILE")
            .ok_or_else(|| io::Error::other("PG_TOKEN_FILE is not set"))?,
    )?;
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

impl Queue {
    /// Commit canonical request bytes once per scope before any network I/O.
    fn enqueue_part(&self, request: Request) -> io::Result<()> {
        let id = request.receipt_id();
        let body = serde_json::to_value(request)?;
        let _lock = crate::atomic::lock(&self.root.join("entries"))?;
        if let Some((_, entry)) = self
            .all_entries()?
            .into_iter()
            .find(|(_, entry)| entry.id == id)
        {
            return if entry.verb == VERB && entry.body == body {
                Ok(())
            } else {
                Err(io::Error::other(
                    "reconciliation identity already has different evidence",
                ))
            };
        }
        self.write_next(
            &Entry {
                id,
                verb: VERB.into(),
                body,
                legacy: false,
                idempotency_key: None,
                outcome: None,
                resolved_by: None,
            },
            self.next_sequence()?,
        )
    }
}
