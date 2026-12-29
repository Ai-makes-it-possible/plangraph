use super::{label, utc, Step};
use crate::lane_delete::valid_sha;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ItemRevision {
    pub key: String,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Header {
    pub schema: u32,
    pub attempt: u32,
    pub batch_id: String,
    pub writer_run_id: String,
    pub repository: String,
    pub items: Vec<ItemRevision>,
    pub time: String,
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Done,
    Running,
    Waiting,
    Broken,
    Released,
    #[serde(alias = "handed over")]
    HandedOver,
    Queued,
    Merged,
    Refused,
    Installed,
    #[serde(alias = "proof missing")]
    ProofMissing,
    #[serde(alias = "open again")]
    OpenAgain,
}

impl State {
    /// These states require no reason from the producer.
    pub(super) fn good(self) -> bool {
        matches!(
            self,
            Self::Done | Self::HandedOver | Self::Merged | Self::Installed
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Evidence {
    Pick(Pick),
    Admission(Admission),
    Write(Write),
    Vote(Vote),
    Landing(Landing),
    Install(Install),
    Outcome(Outcome),
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Pick {
    pub wish: String,
    pub card_digest: String,
    pub brief_digest: String,
    pub created: String,
    pub expires: String,
    pub start_given_by: String,
}

/// Reason recorded when a merged landing retires its admission.
pub const ADMISSION_RELEASE_MERGED: &str = "landing merged";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Admission {
    pub claimant: String,
    pub epochs: BTreeMap<String, u64>,
    pub computer: String,
    pub branch: String,
    pub base: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Passed,
    Failed,
    Unclear,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Write {
    #[serde(deserialize_with = "nullable")]
    pub head: Option<String>,
    pub basis: String,
    pub gate_results: BTreeMap<String, Answer>,
    #[serde(deserialize_with = "nullable")]
    pub check_stamp: Option<String>,
    pub saved_step: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Vote {
    pub head: String,
    pub basis: String,
    pub seats: Vec<Seat>,
    pub waiting_seats: Vec<WaitingSeat>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Seat {
    pub computer: String,
    pub run_id: String,
    pub served_family: String,
    pub from: String,
    pub through: String,
    pub verdict: String,
    pub high: u32,
    pub med: u32,
    pub low: u32,
    pub guarded_path_sentence: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct WaitingSeat {
    pub reason: String,
    #[serde(deserialize_with = "nullable")]
    pub next_try: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Landing {
    pub number: u64,
    pub reviewed_head: String,
    #[serde(deserialize_with = "nullable")]
    pub merge_run_id: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub merge_commit: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub merge_time: Option<String>,
    pub since: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Install {
    pub entries: Vec<Activation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incident: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Activation {
    pub computer: String,
    pub merge_commit_contained: bool,
    pub activation: String,
    pub revision: String,
    pub acceptance_digest: String,
    pub answers: BTreeMap<String, Answer>,
    pub watch_start: String,
    #[serde(deserialize_with = "nullable")]
    pub watch_end: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Outcome {
    pub missing_goals: Vec<String>,
    pub proofs: BTreeMap<String, Proof>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incident: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Proof {
    pub line: String,
    pub reference: String,
}

/// Distinguish a producer's explicit pending value from an incomplete file.
fn nullable<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(deserializer)
}

impl Evidence {
    /// Check the shape and minimum evidence for a receipt without rerunning its producer's gate.
    pub(super) fn valid(&self, step: Step, state: State) -> bool {
        use State::*;
        let ordinary = matches!(state, Running | Waiting | Broken | Done);
        match (step, self) {
            (Step::Pick, Self::Pick(pick)) => {
                ordinary
                    && utc(&pick.created)
                        .zip(utc(&pick.expires))
                        .is_some_and(|(start, end)| start <= end)
            }
            (Step::Admission, Self::Admission(admission)) => {
                (ordinary || state == Released)
                    && label(&admission.computer, 63)
                    && valid_sha(&admission.base)
            }
            (Step::Write, Self::Write(write)) => {
                ordinary
                    && valid_sha(&write.basis)
                    && (state != Done
                        || write.head.as_deref().is_some_and(valid_sha)
                            && write
                                .check_stamp
                                .as_ref()
                                .is_some_and(|stamp| !stamp.is_empty()))
            }
            (Step::Vote, Self::Vote(vote)) => {
                ordinary
                    && valid_sha(&vote.head)
                    && valid_sha(&vote.basis)
                    && (state != Done || !vote.seats.is_empty() && vote.waiting_seats.is_empty())
            }
            (Step::Landing, Self::Landing(landing)) => {
                matches!(state, HandedOver | Running | Waiting | Broken) && landing.valid()
            }
            (Step::LandingQueue, Self::Landing(landing)) => {
                matches!(state, Queued | Merged | Refused)
                    && landing.valid()
                    && (state != Merged
                        || landing.merge_commit.as_deref().is_some_and(valid_sha)
                            && landing.merge_time.as_deref().and_then(utc).is_some()
                            && landing
                                .merge_run_id
                                .as_ref()
                                .is_some_and(|id| !id.is_empty()))
            }
            (Step::Install, Self::Install(install)) => {
                (ordinary || state == Installed)
                    && install.entries.iter().all(|entry| {
                        label(&entry.computer, 63)
                            && utc(&entry.watch_start).is_some_and(|start| {
                                entry
                                    .watch_end
                                    .as_deref()
                                    .is_none_or(|end| utc(end).is_some_and(|end| end >= start))
                            })
                    })
                    && (!matches!(state, Done | Installed) || !install.entries.is_empty())
            }
            (Step::Outcome, Self::Outcome(outcome)) => {
                matches!(state, Merged | Installed | ProofMissing | Done | OpenAgain)
                    && (state != Done || outcome.missing_goals.is_empty())
            }
            _ => false,
        }
    }
}

impl Landing {
    /// A queue or handover receipt must identify the exact pull request and reviewed head.
    fn valid(&self) -> bool {
        self.number > 0 && valid_sha(&self.reviewed_head) && utc(&self.since).is_some()
    }
}
