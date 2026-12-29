//! Project typed producer receipts into page milestones.

use super::{Milestone, Proof, Slot, Stage, Status, DATA_LINK};
use pg_worker_core::run::chain_record::{
    commit_id, Activation, Admission, Common, GoalAnswer, Install, Landing, LandingQueue, Outcome,
    Pick, Receipt, Step, Vote, Write,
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

/// Attach inspectable evidence to a stage.
fn proof(milestone: &mut Milestone, line: String, link: Option<String>) {
    milestone.proofs.push(Proof { line, link });
}

/// Read the display fields of one of the producer's typed steps.
pub(super) trait Show: Step {
    const STAGE: Stage;
    const SLOT: Slot = Slot::Stage(Self::STAGE);

    /// Fill producer-specific evidence into the common milestone.
    fn apply(&self, row: &mut Observation);

    /// Whether the receipt has the evidence the page needs to mark this stage done.
    fn proves_done(&self) -> bool {
        true
    }
}

impl Observation {
    /// Keep the producer's binding and project only fields the page can show or correlate.
    pub(super) fn from_receipt<T: Show>(receipt: Receipt<T>) -> Self {
        let Receipt { common, detail } = receipt;
        let state = match common.state.as_str() {
            "released"
                if T::STAGE == Stage::Admission
                    && common.reason.as_deref() == Some("landing merged") =>
            {
                Status::Done
            }
            "merged" if T::STAGE == Stage::Land => Status::Done,
            "merged" | "installed" if T::STAGE == Stage::Close => Status::Running,
            "saved" | "running" | "handed over" => Status::Running,
            "waiting" | "queued" | "proof missing" => Status::Waiting,
            "broken" | "failed" | "refused" | "open again" | "released" => Status::Broken,
            state if T::GOOD.contains(&state) => Status::Done,
            _ => Status::Missing,
        };
        let mut row = Self {
            milestone: Milestone {
                step: T::STAGE,
                state,
                at: Some(common.time.timestamp()),
                reason: common.reason.clone(),
                link: Some(DATA_LINK.into()),
                proofs: Vec::new(),
                incident: None,
            },
            common,
            head: None,
            pull: None,
            writer: None,
            detail: serde_json::to_value(&detail).expect("receipt is JSON serializable"),
        };
        detail.apply(&mut row);
        if state == Status::Missing || state == Status::Done && !detail.proves_done() {
            row.milestone = Milestone::missing(
                T::STAGE,
                "The receipt does not contain complete proof for this stage.",
            );
        }
        row
    }
}

impl Show for Pick {
    const STAGE: Stage = Stage::Pick;

    /// Display the wish link and the recorded selection reason.
    fn apply(&self, row: &mut Observation) {
        let (common, milestone) = (&row.common, &mut row.milestone);
        if let Some(wish) = self.wish.as_str() {
            milestone.link = Some(wish.to_owned());
        }
        if let (Status::Done, Some(reason)) = (milestone.state, &common.reason) {
            proof(milestone, reason.clone(), None);
        }
    }
}

impl Show for Admission {
    const STAGE: Stage = Stage::Admission;

    /// Link admission to the producer's pinned base commit.
    fn apply(&self, row: &mut Observation) {
        let (common, milestone) = (&row.common, &mut row.milestone);
        milestone.link = commit_link(&common.repository, &self.base_commit);
        row.writer = Some(self.computer.clone());
    }
}

impl Show for Write {
    const STAGE: Stage = Stage::Write;

    /// Link to the stored commit when the write names a full head.
    fn apply(&self, row: &mut Observation) {
        let (common, milestone) = (&row.common, &mut row.milestone);
        row.head = commit_id(&self.head).then(|| self.head.clone());
        if let Some(link) = commit_link(&common.repository, &self.head) {
            milestone.link = Some(link);
        }
        if !self.check_stamp.is_empty() {
            proof(
                milestone,
                format!("Check stamp: {}", self.check_stamp),
                None,
            );
        }
    }

    /// A completed check must identify the checked head and its stamp.
    fn proves_done(&self) -> bool {
        commit_id(&self.head) && !self.check_stamp.is_empty()
    }
}

impl Show for Vote {
    const STAGE: Stage = Stage::Review;

    /// Link the vote to the exact reviewed commit.
    fn apply(&self, row: &mut Observation) {
        let (common, milestone) = (&row.common, &mut row.milestone);
        row.head = Some(self.head.clone());
        milestone.link = commit_link(&common.repository, &self.head);
        for seat in &self.seats {
            milestone.proofs.push(Proof {
                line: format!(
                    "{} ({}, {}): {}. HIGH {}, MED {}, LOW {}. {}",
                    seat.run_id,
                    seat.served_family,
                    seat.computer,
                    seat.verdict,
                    seat.high,
                    seat.med,
                    seat.low,
                    seat.guarded_paths
                )
                .trim_end()
                .into(),
                link: commit_link(&common.repository, &seat.through),
            });
        }
        for wait in &self.waiting {
            milestone.proofs.push(Proof {
                line: format!(
                    "{}: {}. Next try {}.",
                    wait.seat,
                    wait.reason,
                    wait.next_try.to_rfc3339()
                ),
                link: None,
            });
        }
    }

    /// Acceptance requires supporting votes for a range ending at the reviewed head.
    fn proves_done(&self) -> bool {
        commit_id(&self.head)
            && self.waiting.is_empty()
            && self.seats.iter().any(|seat| seat.through == self.head)
            && self.seats.iter().all(|seat| {
                seat.high == 0
                    && commit_id(&seat.from)
                    && commit_id(&seat.through)
                    && (seat.verdict.eq_ignore_ascii_case("accept")
                        || seat.verdict.eq_ignore_ascii_case("pass"))
            })
    }
}

impl Show for Landing {
    const STAGE: Stage = Stage::Land;

    /// Link to the pull request and use the actual merge time when present.
    fn apply(&self, row: &mut Observation) {
        let (common, milestone) = (&row.common, &mut row.milestone);
        milestone.link = Some(format!(
            "https://github.com/{}/pull/{}",
            common.repository, self.number
        ));
        row.head = Some(self.reviewed_head.clone());
        row.pull = Some(self.number);
        match (common.state.as_str(), self.merge_time) {
            ("merged", Some(time)) => milestone.at = Some(time.timestamp()),
            ("merged", None) => {
                milestone.state = Status::Waiting;
                milestone
                    .reason
                    .get_or_insert_with(|| "The merge time has not been recorded.".into());
            }
            ("queued", _) => {
                milestone
                    .reason
                    .get_or_insert_with(|| "The pull request is queued.".into());
            }
            _ => {}
        }
    }
}

impl Show for LandingQueue {
    const STAGE: Stage = Stage::Land;
    const SLOT: Slot = Slot::Queue;

    /// Display the controller's canonical landing fields.
    fn apply(&self, row: &mut Observation) {
        self.landing.apply(row);
    }
}

impl Show for Install {
    const STAGE: Stage = Stage::Install;

    /// Keep the most recent activation per computer and show any failed or incomplete watch.
    fn apply(&self, row: &mut Observation) {
        let (common, milestone) = (&row.common, &mut row.milestone);
        milestone.incident.clone_from(&self.incident);
        let (mut failed, mut watching) = (false, false);
        for entry in latest_activations(&self.entries).values() {
            failed |= !entry.contains_merge_commit;
            watching |= entry.watch_end > common.time;
            let readback = if entry.contains_merge_commit {
                "contains the merge commit"
            } else {
                "does not contain the merge commit"
            };
            milestone.proofs.push(Proof {
                line: format!(
                    "{} activation {} {readback}. Readback digest: {}. Watch {} to {}.",
                    entry.computer,
                    entry.activation,
                    entry.acceptance_digest,
                    entry.watch_start.to_rfc3339(),
                    entry.watch_end.to_rfc3339()
                ),
                link: commit_link(&common.repository, &entry.revision),
            });
            for (goal, answer) in &entry.answers {
                failed |= *answer == GoalAnswer::Failed;
                watching |= *answer == GoalAnswer::Unclear;
                let answer = match answer {
                    GoalAnswer::Passed => "passed",
                    GoalAnswer::Failed => "failed",
                    GoalAnswer::Unclear => "unclear",
                };
                proof(
                    milestone,
                    format!("{}: {goal} {answer}.", entry.computer),
                    None,
                );
            }
        }
        if milestone.state == Status::Done {
            if failed {
                milestone.state = Status::Broken;
                milestone
                    .reason
                    .get_or_insert_with(|| "An installation or watch check failed.".into());
            } else if watching {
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
    fn apply(&self, row: &mut Observation) {
        let milestone = &mut row.milestone;
        milestone.incident.clone_from(&self.incident);
        for answer in self.proofs.values() {
            proof(
                milestone,
                answer.line.clone(),
                Some(answer.reference.clone()),
            );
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
    commit_id(sha).then(|| format!("https://github.com/{repo}/commit/{sha}"))
}
