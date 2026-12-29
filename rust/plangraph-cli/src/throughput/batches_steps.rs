//! Project typed producer receipts into page milestones.

use super::{Milestone, Proof, Stage, Status, DATA_LINK};
use pg_worker_core::run::chain_record::{
    Activation, Admission, Common, GoalAnswer, Install, Landing, LandingQueue, Outcome, Pick,
    Receipt, Step, Vote, Write,
};
use serde_json::Value;
use std::collections::BTreeMap;

/// Data needed to pick a milestone and check that it agrees with its neighbors.
#[derive(Clone, PartialEq)]
pub(super) struct Observation {
    pub common: Common,
    pub milestone: Milestone,
    pub head: Option<String>,
    pub pull: Option<u64>,
    pub writer: Option<String>,
    // Check equality of same-attempt evidence even when a differing field is not displayed.
    detail: Value,
}

/// Read the display fields of one of the producer's typed steps.
pub(super) trait Show: Step {
    const STAGE: Stage;

    /// Fill producer-specific evidence into the common milestone.
    fn apply(&self, common: &Common, milestone: &mut Milestone);

    /// Whether the receipt has the evidence the page needs to mark this stage done.
    fn proves_done(&self) -> bool {
        true
    }

    /// The exact head pin recorded by write, review or landing.
    fn head(&self) -> Option<&str> {
        None
    }

    /// The pull request bound to landing evidence.
    fn pull(&self) -> Option<u64> {
        None
    }

    /// The writer computer recorded by admission.
    fn writer(&self) -> Option<&str> {
        None
    }
}

impl Observation {
    /// Keep the producer's binding and project only fields the page can show or correlate.
    pub(super) fn from_receipt<T: Show>(receipt: Receipt<T>) -> Self {
        let Receipt { common, detail } = receipt;
        let state = match common.state.as_str() {
            "released" if T::STAGE == Stage::Admission => {
                if common.reason.as_deref() == Some("landing merged") {
                    Status::Done
                } else {
                    Status::Broken
                }
            }
            "merged" | "installed" if T::STAGE == Stage::Close => Status::Running,
            "saved" | "running" | "handed over" => Status::Running,
            "waiting" | "queued" | "proof missing" => Status::Waiting,
            "broken" | "failed" | "refused" | "open again" | "released" => Status::Broken,
            state if T::GOOD.contains(&state) => Status::Done,
            _ => Status::Missing,
        };
        let mut milestone = Milestone::missing(T::STAGE);
        if state != Status::Missing && (state != Status::Done || detail.proves_done()) {
            milestone.state = state;
            milestone.at = Some(common.time.timestamp());
            milestone.reason.clone_from(&common.reason);
            milestone.link = Some(DATA_LINK.into());
            detail.apply(&common, &mut milestone);
        }
        Self {
            common,
            milestone,
            head: detail.head().map(str::to_owned),
            pull: detail.pull(),
            writer: detail.writer().map(str::to_owned),
            detail: serde_json::to_value(detail).expect("receipt is JSON serializable"),
        }
    }
}

impl Show for Pick {
    const STAGE: Stage = Stage::Pick;

    /// Display the wish link and the recorded selection reason.
    fn apply(&self, common: &Common, milestone: &mut Milestone) {
        if let Some(wish) = self.wish.as_str() {
            milestone.link = Some(wish.to_owned());
        }
        if let (Status::Done, Some(reason)) = (milestone.state, &common.reason) {
            milestone.proofs.push(Proof {
                line: reason.clone(),
                link: None,
            });
        }
    }
}

impl Show for Admission {
    const STAGE: Stage = Stage::Admission;

    /// Link admission to the producer's pinned base commit.
    fn apply(&self, common: &Common, milestone: &mut Milestone) {
        milestone.link = commit_link(&common.repository, &self.base_commit);
    }

    /// The admission must name the retained or authenticated writer.
    fn writer(&self) -> Option<&str> {
        Some(&self.computer)
    }
}

impl Show for Write {
    const STAGE: Stage = Stage::Write;

    /// Link to the stored commit when the write names a full head.
    fn apply(&self, common: &Common, milestone: &mut Milestone) {
        if let Some(link) = commit_link(&common.repository, &self.head) {
            milestone.link = Some(link);
        }
    }

    /// A completed check must identify the checked head and its stamp.
    fn proves_done(&self) -> bool {
        self.head().is_some() && !self.check_stamp.is_empty()
    }

    /// A pending write without a commit cannot prove a review or landing.
    fn head(&self) -> Option<&str> {
        pg_worker_core::lane_delete::valid_sha(&self.head).then_some(&self.head)
    }
}

impl Show for Vote {
    const STAGE: Stage = Stage::Review;

    /// Link the vote to the exact reviewed commit.
    fn apply(&self, common: &Common, milestone: &mut Milestone) {
        milestone.link = commit_link(&common.repository, &self.head);
    }

    /// An accepted review must record its seats and have no remaining waits.
    fn proves_done(&self) -> bool {
        pg_worker_core::lane_delete::valid_sha(&self.head)
            && !self.seats.is_empty()
            && self.waiting.is_empty()
    }

    /// Supply the vote's head for comparison with the writer.
    fn head(&self) -> Option<&str> {
        Some(&self.head)
    }
}

impl Show for Landing {
    const STAGE: Stage = Stage::Land;

    /// Link to the pull request and use the actual merge time when present.
    fn apply(&self, common: &Common, milestone: &mut Milestone) {
        milestone.link = Some(format!(
            "https://github.com/{}/pull/{}",
            common.repository, self.number
        ));
        if common.state == "merged" {
            milestone.at = self.merge_time.map(|time| time.timestamp());
        }
    }

    /// Supply the head reviewed for handoff.
    fn head(&self) -> Option<&str> {
        Some(&self.reviewed_head)
    }

    /// Supply the PR number that must match the queue receipt.
    fn pull(&self) -> Option<u64> {
        Some(self.number)
    }
}

impl Show for LandingQueue {
    const STAGE: Stage = Stage::Land;

    /// Display the canonical landing fields of the controller's queue receipt.
    fn apply(&self, common: &Common, milestone: &mut Milestone) {
        self.landing.apply(common, milestone);
    }

    /// Supply the reviewed head bound to this queue receipt.
    fn head(&self) -> Option<&str> {
        self.landing.head()
    }

    /// Supply the PR number bound to this queue receipt.
    fn pull(&self) -> Option<u64> {
        self.landing.pull()
    }
}

impl Show for Install {
    const STAGE: Stage = Stage::Install;

    /// Keep the most recent activation per computer and show any failed or incomplete watch.
    fn apply(&self, common: &Common, milestone: &mut Milestone) {
        milestone.incident.clone_from(&self.incident);
        let latest = latest_activations(&self.entries);
        if let Some(entry) = latest.values().max_by_key(|entry| entry.watch_start) {
            if let Some(link) = commit_link(&common.repository, &entry.revision) {
                milestone.link = Some(link);
            }
        }
        if milestone.state == Status::Done {
            if latest.values().any(|entry| {
                !entry.contains_merge_commit
                    || entry
                        .answers
                        .values()
                        .any(|answer| *answer == GoalAnswer::Failed)
            }) {
                milestone.state = Status::Broken;
                milestone
                    .reason
                    .get_or_insert_with(|| "An installation or watch check failed.".into());
            } else if latest.values().any(|entry| {
                entry.watch_end > common.time
                    || entry
                        .answers
                        .values()
                        .any(|answer| *answer == GoalAnswer::Unclear)
            }) {
                milestone.state = Status::Running;
            }
        }
    }

    /// A completed installation needs at least one activation with a valid watch interval.
    fn proves_done(&self) -> bool {
        !self.entries.is_empty()
            && self
                .entries
                .iter()
                .all(|entry| entry.watch_start <= entry.watch_end)
    }
}

/// A new activation supersedes earlier watch observations on the same computer.
fn latest_activations(entries: &[Activation]) -> BTreeMap<&str, &Activation> {
    let mut by_computer: BTreeMap<&str, &Activation> = BTreeMap::new();
    for entry in entries {
        let latest = by_computer.entry(&entry.computer).or_insert(entry);
        if entry.watch_start >= latest.watch_start {
            *latest = entry;
        }
    }
    by_computer
}

impl Show for Outcome {
    const STAGE: Stage = Stage::Close;

    /// Use the outcome's recorded goal proof lines and references.
    fn apply(&self, _: &Common, milestone: &mut Milestone) {
        milestone.incident.clone_from(&self.incident);
        for proof in self.proofs.values() {
            milestone.proofs.push(Proof {
                line: proof.line.clone(),
                link: Some(proof.reference.clone()),
            });
        }
        if let Some(proof) = milestone.proofs.iter().find_map(|proof| proof.link.clone()) {
            milestone.link = Some(proof);
        }
    }

    /// A batch with goals still missing their proofs cannot be shown as closed.
    fn proves_done(&self) -> bool {
        self.missing_goals.is_empty()
    }
}

/// Build a GitHub commit link only for a full verified object ID.
fn commit_link(repo: &str, sha: &str) -> Option<String> {
    pg_worker_core::lane_delete::valid_sha(sha)
        .then(|| format!("https://github.com/{repo}/commit/{sha}"))
}
