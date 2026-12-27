//! Per-item closing results within the batch outcome receipt.
use super::{commit_id, nonblank, Common, Outcome, Proof, Step};
use crate::redact::redact;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct OutcomeEntry {
    pub key: String,
    pub state: String,
    pub missing_goals: Vec<String>,
    pub proofs: BTreeMap<String, Proof>,
}

impl Step for Outcome {
    const FILE: &'static str = "outcome.json";
    const GOOD: &'static [&'static str] = &["merged", "installed", "done"];

    /// Bind each per-item result to a distinct member of the batch.
    fn valid(&self, common: &Common) -> bool {
        let mut keys = BTreeSet::new();
        self.entries.iter().all(|entry| {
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
                && entry.proofs.iter().all(|(point, proof)| {
                    words(point) && words(&proof.line) && valid_proof_reference(proof)
                })
        })
    }
}

/// Permit exact commit IDs in the two commit reference formats.
fn valid_proof_reference(proof: &Proof) -> bool {
    let prefix = match proof.line.as_str() {
        "merged on main" => "landing-queue.json ",
        "review accepted" => "vote.json ",
        _ => return words(&proof.reference),
    };
    proof.reference.strip_prefix(prefix).is_some_and(commit_id)
}

/// Keep outcome explanations bounded and free of credential-shaped data.
fn words(value: &str) -> bool {
    nonblank(value) && value.len() <= 8192 && redact(value) == value
}
