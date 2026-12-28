//! Serving provenance belongs to the same owner-bound attempt as its batch vote.
use super::*;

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

impl Vote {
    /// An accepted batch receipt needs serving evidence from every seat.
    pub fn witnessed_acceptance(&self) -> bool {
        !self.seats.is_empty()
            && self
                .seats
                .iter()
                .all(|seat| self.counting_witness(seat, true).is_some())
    }

    /// A bound seat may supply a positive vote only with an eligible serving witness.
    pub fn counting_witness(&self, seat: &Seat, allow_cli_reported: bool) -> Option<Witness> {
        if self.writer_families.is_empty()
            || self.writer_families.contains(&seat.served_family)
            || seat.through != self.head
            || seat.verdict != "ACCEPT"
            || seat.high != 0
        {
            return None;
        }
        self.witnesses
            .get(&seat.run_id)
            .copied()
            .filter(|kind| allow_cli_reported || *kind == Witness::Witnessed)
    }
}

impl Step for Vote {
    const FILE: &'static str = "vote.json";
    const GOOD: &'static [&'static str] = &["accepted"];

    /// Bind every completed seat and wait to the same full review range.
    fn valid(&self, common: &Common) -> bool {
        // Older receipts have no serving identity fields. They remain readable and
        // transportable, but review readers require the writer-family binding.
        if self.writer_families.is_empty()
            && self.witnesses.is_empty()
            && self.seats.iter().all(|seat| seat.served_model.is_empty())
        {
            return true;
        }
        let base = self.basis["base"].as_str();
        let mut families = BTreeSet::new();
        commit_id(&self.head)
            && base.is_some_and(|base| commit_id(base) && base != self.head)
            && self.basis["head"] == self.head
            && !self.writer_families.is_empty()
            && self.writer_families.iter().all(|family| nonblank(family))
            && self.seats.len() <= 2
            && self.seats.iter().all(|seat| {
                nonblank(&seat.computer)
                    && record::valid_run_id(&seat.run_id)
                    && nonblank(&seat.served_family)
                    && nonblank(&seat.served_model)
                    && !self.writer_families.contains(&seat.served_family)
                    && families.insert(&seat.served_family)
                    && Some(seat.from.as_str()) == base
                    && seat.through == self.head
                    && matches!(seat.verdict.as_str(), "ACCEPT" | "REQUEST_CHANGES")
                    && seat
                        .guarded_paths
                        .lines()
                        .all(|line| crate::landing_vote::coverage(line).is_some())
            })
            && self
                .witnesses
                .keys()
                .all(|id| self.seats.iter().filter(|seat| &seat.run_id == id).count() == 1)
            && match common.state.as_str() {
                "accepted" => {
                    !self.seats.is_empty()
                        && self.waiting.is_empty()
                        && self
                            .seats
                            .iter()
                            .all(|seat| seat.verdict == "ACCEPT" && seat.high == 0)
                }
                "request_changes" => {
                    self.waiting.is_empty()
                        && self
                            .seats
                            .iter()
                            .any(|seat| seat.verdict == "REQUEST_CHANGES")
                }
                "waiting" => {
                    !self.waiting.is_empty()
                        && self
                            .waiting
                            .iter()
                            .all(|seat| nonblank(&seat.seat) && nonblank(&seat.reason))
                }
                _ => false,
            }
    }
}

/// Read an owner-bound vote, checking any head already observed on the writer record.
pub fn review_vote(state: &Path, writer: &Value) -> io::Result<Option<Receipt<Vote>>> {
    read_review_vote(writer, |run, owner| read_bound::<Vote>(state, run, owner))
}

/// Read a vote under the same filesystem trust rules as the Keeper's spawner records.
pub fn trusted_review_vote(state: &Path, writer: &Value) -> io::Result<Option<Receipt<Vote>>> {
    read_review_vote(writer, |run, owner| {
        let file = record_file::open_owned(
            &state.join("runs"),
            &[run, "chain"],
            Vote::FILE,
            false,
            false,
        );
        decode_receipt(file, run, Some(owner))
    })
}

/// Apply the same provenance and exact-head checks to every vote reader.
fn read_review_vote(
    writer: &Value,
    read: impl FnOnce(&str, Option<&str>) -> io::Result<Option<Receipt<Vote>>>,
) -> io::Result<Option<Receipt<Vote>>> {
    if writer["role"] != "implement" {
        return Err(io::Error::other("chain vote requires a writer run"));
    }
    let run = writer["run_id"]
        .as_str()
        .filter(|run| record::valid_run_id(run))
        .ok_or_else(|| io::Error::other("writer run id is invalid"))?;
    let owner = writer_owner(writer)?;
    let vote = read(run, owner)?;
    let head = writer["final_head"]
        .as_str()
        .or(writer["head_sha"].as_str());
    // Old votes can be read and superseded, but an acceptance needs evidence for every seat.
    let vote = vote.filter(|vote| {
        !vote.detail.writer_families.is_empty()
            && (vote.common.state != "accepted" || vote.detail.witnessed_acceptance())
    });
    if vote.as_ref().is_some_and(|vote| match head {
        Some(head) => vote.detail.head != head,
        None => owner.is_none(),
    }) {
        return Err(io::Error::other("chain vote names another head"));
    }
    Ok(vote)
}

/// The native batch dispatch binds its roster and its parent writer to each seat record.
pub fn is_batch_seat(record: &Value) -> bool {
    record["role"] == "review"
        && record["native_writer_run"].is_string()
        && record["item_keys"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
}
