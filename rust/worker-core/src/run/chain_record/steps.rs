//! Wire fields for the feeder, writer, review, landing and Keeper steps.
use super::{id, object_id, valid_item_key, valid_run_id, words, Common, Step};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Pick {
    pub wish: String,
    pub card_digest: String,
    pub brief_digest: String,
    pub created: String,
    pub expires: String,
    pub start_given_by: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Admission {
    pub claimant: String,
    pub epochs: BTreeMap<String, u64>,
    pub computer: String,
    pub branch: String,
    pub base_commit: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Write {
    pub exact_head: String,
    pub basis: String,
    pub gate_results: BTreeMap<String, String>,
    pub check_stamp: String,
    pub saved_step: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Seat {
    pub computer: String,
    pub run_id: String,
    pub family: String,
    pub from: String,
    pub to: String,
    pub verdict: String,
    pub high: u32,
    pub med: u32,
    pub low: u32,
    pub guarded_path_sentence: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WaitingSeat {
    pub family: String,
    pub reason: String,
    pub next_try: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Vote {
    pub exact_head: String,
    pub basis: String,
    pub seats: Vec<Seat>,
    pub waiting: Vec<WaitingSeat>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Landing {
    pub number: u64,
    pub reviewed_head: String,
    pub merge_run_id: Option<u64>,
    pub merge_commit: Option<String>,
    pub merge_time: Option<String>,
    pub since: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct LandingQueue(pub Landing);

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProofLine {
    pub point: String,
    pub line: String,
    pub reference: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OutcomeEntry {
    pub key: String,
    pub state: String,
    pub missing_goals: Vec<String>,
    pub proofs: Vec<ProofLine>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Outcome {
    pub entries: Vec<OutcomeEntry>,
}

/// Check a UTC timestamp on the wire.
fn utc(value: &str) -> bool {
    value.ends_with('Z') && chrono::DateTime::parse_from_rfc3339(value).is_ok()
}

impl Step for Pick {
    const FILE: &'static str = "pick.json";

    /// The selection carries the reviewed inputs and its validity interval.
    fn valid(&self, common: &Common) -> bool {
        valid_item_key(&self.wish)
            && object_id(&self.card_digest)
            && object_id(&self.brief_digest)
            && utc(&self.created)
            && utc(&self.expires)
            && words(&self.start_given_by)
            && common.reason.is_some()
    }
}

impl Step for Admission {
    const FILE: &'static str = "admission.json";

    /// Every admitted item has the current claimant reference and its epoch.
    fn valid(&self, common: &Common) -> bool {
        words(&self.claimant)
            && id(&self.computer)
            && words(&self.branch)
            && object_id(&self.base_commit)
            && self.epochs.len() == common.items.len()
            && common
                .items
                .iter()
                .all(|item| self.epochs.contains_key(&item.key))
    }
}

impl Step for Write {
    const FILE: &'static str = "write.json";

    /// Keep the writer's exact code identities and checked, safe result fields.
    fn valid(&self, _: &Common) -> bool {
        object_id(&self.exact_head)
            && object_id(&self.basis)
            && words(&self.saved_step)
            && id(&self.check_stamp)
            && self
                .gate_results
                .iter()
                .all(|(name, result)| id(name) && words(result))
    }
}

impl Step for Vote {
    const FILE: &'static str = "vote.json";

    /// Keep seats pinned to their run and commit range for the vote consumer.
    fn valid(&self, _: &Common) -> bool {
        object_id(&self.exact_head)
            && object_id(&self.basis)
            && self.seats.iter().all(|seat| {
                id(&seat.computer)
                    && valid_run_id(&seat.run_id)
                    && id(&seat.family)
                    && object_id(&seat.from)
                    && object_id(&seat.to)
                    && id(&seat.verdict)
                    && seat.guarded_path_sentence.as_deref().is_none_or(words)
            })
            && self
                .waiting
                .iter()
                .all(|seat| id(&seat.family) && words(&seat.reason) && utc(&seat.next_try))
    }
}

impl Step for Landing {
    const FILE: &'static str = "landing.json";

    /// A writer's handover identifies the reviewed head, retaining the queue's separate record.
    fn valid(&self, common: &Common) -> bool {
        common.state == "handed over"
            && self.number != 0
            && object_id(&self.reviewed_head)
            && utc(&self.since)
    }
}

impl Step for LandingQueue {
    const FILE: &'static str = "landing-queue.json";

    /// Only the terminal merged state can carry the complete merge proof.
    fn valid(&self, common: &Common) -> bool {
        let landing = &self.0;
        landing.number != 0
            && object_id(&landing.reviewed_head)
            && utc(&landing.since)
            && match common.state.as_str() {
                "merged" => {
                    landing.merge_run_id.is_some_and(|run| run > 0)
                        && landing.merge_commit.as_deref().is_some_and(object_id)
                        && landing.merge_time.as_deref().is_some_and(utc)
                }
                "queued" | "refused" => common.reason.is_some() && landing.merge_commit.is_none(),
                _ => false,
            }
    }
}

impl Step for Outcome {
    const FILE: &'static str = "outcome.json";

    /// Every outcome belongs to an item in this batch and carries only safe proof references.
    fn valid(&self, common: &Common) -> bool {
        let mut keys = BTreeSet::new();
        !self.entries.is_empty()
            && self.entries.iter().all(|entry| {
                common.items.iter().any(|item| item.key == entry.key)
                    && keys.insert(&entry.key)
                    && matches!(
                        entry.state.as_str(),
                        "merged" | "installed" | "proof missing" | "done" | "open again"
                    )
                    && (entry.state != "proof missing" || !entry.missing_goals.is_empty())
                    && (entry.state != "done"
                        || (entry.missing_goals.is_empty() && !entry.proofs.is_empty()))
                    && entry.missing_goals.iter().all(|goal| words(goal))
                    && entry.proofs.iter().all(|proof| {
                        words(&proof.point) && words(&proof.line) && valid_proof_reference(proof)
                    })
            })
    }
}

/// Permit exact commit IDs in the two commit reference formats.
fn valid_proof_reference(proof: &ProofLine) -> bool {
    let prefix = match proof.line.as_str() {
        "merged on main" => "landing-queue.json ",
        "review accepted" => "vote.json ",
        _ => return words(&proof.reference),
    };
    proof
        .reference
        .strip_prefix(prefix)
        .is_some_and(|commit| commit.len() == 40 && object_id(commit))
}

#[test]
/// Full commit references are allowed only in the two commit proof forms.
fn close_proof_regression_full_commit_reference() {
    let mut common = Common {
        schema: 1,
        attempt: 1,
        batch_id: "batch".into(),
        writer_run_id: "run-writer".into(),
        repository: "fixture/repo".into(),
        time: "2026-12-26T16:00:00Z".into(),
        state: "done".into(),
        reason: None,
        items: Vec::new(),
    };
    let commit = "a".repeat(40);
    common.items.push(super::ItemRevision {
        key: "fixture:CASE".into(),
        revision: commit.clone(),
    });
    let mut outcome = Outcome {
        entries: vec![OutcomeEntry {
            key: "fixture:CASE".into(),
            state: "done".into(),
            missing_goals: Vec::new(),
            proofs: vec![ProofLine {
                point: "Merged".into(),
                line: "merged on main".into(),
                reference: format!("landing-queue.json {commit}"),
            }],
        }],
    };
    assert!(outcome.valid(&common));
    for bad in [
        format!("landing-queue.json {commit}aa"),
        format!("install.json {commit}"),
        format!("landing-queue.json {commit} extra"),
    ] {
        outcome.entries[0].proofs[0].reference = bad;
        assert!(!outcome.valid(&common));
    }
}
