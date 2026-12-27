//! Serving provenance belongs to the same owner-bound attempt as its batch vote.
use super::{read_vote, Common, Receipt, Step, Vote};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, io, path::Path};

/// How a completed review reported its serving identity.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Witness {
    Witnessed,
    CliReported,
}

impl Witness {
    /// Recognize the serving evidence used by native and checked review results.
    pub fn from_source(kind: &Value) -> Option<Self> {
        match kind.as_str()? {
            "response-side-gateway-call-log" | "native_harness" => Some(Self::Witnessed),
            "cli_reported" => Some(Self::CliReported),
            _ => None,
        }
    }
}

/// The vote contract plus optional, per-seat serving provenance in the same file.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct VoteEvidence {
    #[serde(flatten)]
    pub vote: Vote,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub witnesses: BTreeMap<String, Witness>,
}

impl Step for VoteEvidence {
    const FILE: &'static str = Vote::FILE;
    const GOOD: &'static [&'static str] = Vote::GOOD;

    /// A witness can only describe one of the receipt's completed seats.
    fn valid(&self, common: &Common) -> bool {
        self.vote.valid(common)
            && self.witnesses.keys().all(|id| {
                self.vote
                    .seats
                    .iter()
                    .filter(|seat| &seat.run_id == id)
                    .count()
                    == 1
            })
    }
}

/// Read provenance under the same writer-owner and exact-head checks as the queue's vote.
pub fn review_vote_evidence(
    state: &Path,
    writer: &Value,
) -> io::Result<Option<Receipt<VoteEvidence>>> {
    read_vote(state, writer, |detail: &VoteEvidence| &detail.vote.head)
}

/// The native batch dispatch binds its roster and its parent writer to each seat record.
pub fn is_batch_seat(record: &Value) -> bool {
    record["role"] == "review"
        && record["native_writer_run"].is_string()
        && record["item_keys"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
}
