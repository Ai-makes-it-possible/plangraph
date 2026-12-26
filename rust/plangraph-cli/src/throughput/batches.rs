//! The eight stages published on Now from the receipts that still exist.
use pg_worker_core::run::chain_record::{utc, ChainRecord, Evidence, Step};
use serde::Serialize;
use std::{cmp::Reverse, collections::BTreeMap};

#[path = "batches_sources.rs"]
mod sources;
pub(crate) use sources::{read, UnmatchedRun};
#[path = "batches_steps.rs"]
mod steps;
use steps::milestone;

pub(crate) const WINDOW: i64 = 48 * 60 * 60;
const DATA_LINK: &str = "./batches.json";

pub(crate) struct Run {
    id: String,
    computer: String,
    batch: Option<BatchIdentity>,
    receipts: Vec<(Step, ChainRecord)>,
}

struct BatchIdentity {
    id: String,
    repo: String,
    items: Vec<String>,
    at: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    Pick,
    Admission,
    Write,
    Review,
    Land,
    Install,
    Close,
    Shown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Done,
    Running,
    Waiting,
    Broken,
    Missing,
}

#[derive(Serialize)]
pub(crate) struct Proof {
    pub line: String,
    pub link: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Milestone {
    pub step: Stage,
    pub state: Status,
    pub at: Option<i64>,
    pub reason: Option<String>,
    pub link: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub proofs: Vec<Proof>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incident: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Batch {
    pub id: String,
    #[serde(skip)]
    pub repository: String,
    pub computer: String,
    pub items: Vec<String>,
    pub updated_at: i64,
    pub steps: [Milestone; 8],
}

impl Batch {
    /// The first failed stage owned by H1, B1, B4 or B3.
    pub(crate) fn first_broken(&self) -> Option<&Milestone> {
        self.steps[..5]
            .iter()
            .find(|step| step.state == Status::Broken)
    }
}

/// Project each batch once, attributed to the writer whose matching chain is selected.
pub(crate) fn project(runs: impl IntoIterator<Item = Run>, now: i64) -> Vec<Batch> {
    use std::collections::btree_map::Entry;
    let mut writers = BTreeMap::<_, Candidate>::new();
    for candidate in runs.into_iter().flat_map(|run| candidates(run, now)) {
        let key = (
            candidate.identity.repo.clone(),
            candidate.identity.id.clone(),
            candidate.run_id.clone(),
            candidate.computer.clone(),
            candidate.revisions.clone(),
        );
        match writers.entry(key) {
            Entry::Vacant(slot) => {
                slot.insert(candidate);
            }
            Entry::Occupied(mut slot) => slot.get_mut().join(candidate),
        }
    }
    let mut batches = BTreeMap::<_, Candidate>::new();
    for candidate in writers.into_values() {
        let key = (
            candidate.identity.repo.clone(),
            candidate.identity.id.clone(),
        );
        match batches.entry(key) {
            Entry::Vacant(slot) => {
                slot.insert(candidate);
            }
            Entry::Occupied(mut slot) if candidate.rank() > slot.get().rank() => {
                slot.insert(candidate);
            }
            Entry::Occupied(_) => {}
        }
    }
    let mut rows: Vec<_> = batches
        .into_values()
        .filter(|batch| batch.identity.at >= now.saturating_sub(WINDOW))
        .map(|batch| batch.row(now))
        .collect();
    rows.sort_by_key(|row| {
        let has = |status| row.steps.iter().any(|step| step.state == status);
        (
            !has(Status::Broken),
            !has(Status::Waiting),
            Reverse(row.updated_at),
            row.id.clone(),
        )
    });
    rows
}

struct Candidate {
    identity: BatchIdentity,
    revisions: Vec<(String, u64)>,
    run_id: String,
    computer: String,
    steps: BTreeMap<Step, Attempt>,
}

struct Attempt {
    number: u32,
    record: Option<ChainRecord>,
}

impl Attempt {
    /// A newer attempt replaces a prior one. Contradictory copies of an attempt prove nothing.
    fn join(&mut self, other: &Self) {
        if other.number > self.number {
            self.number = other.number;
            self.record.clone_from(&other.record);
        } else if other.number == self.number && self.record != other.record {
            self.record = None;
        }
    }
}

/// Retain only records bound to this writer and publication time.
fn candidates(run: Run, now: i64) -> impl Iterator<Item = Candidate> {
    let mut groups: BTreeMap<_, Candidate> = BTreeMap::new();
    for (step, record) in run.receipts {
        let h = &record.header;
        let Some(at) = utc(&h.time).filter(|at| *at <= now) else {
            continue;
        };
        if h.writer_run_id != run.id
            || matches!(&record.evidence, Evidence::Admission(a) if a.computer != run.computer)
        {
            continue;
        }
        let items: Vec<_> = h.items.iter().map(|item| item.key.clone()).collect();
        if run.batch.as_ref().is_some_and(|identity| {
            (
                identity.id.as_str(),
                identity.repo.as_str(),
                &identity.items,
            ) != (h.batch_id.as_str(), h.repository.as_str(), &items)
        }) {
            continue;
        }
        let revisions: Vec<_> = h
            .items
            .iter()
            .map(|item| (item.key.clone(), item.revision))
            .collect();
        let group = groups
            .entry((h.repository.clone(), h.batch_id.clone(), revisions.clone()))
            .or_insert_with(|| Candidate {
                identity: BatchIdentity {
                    id: h.batch_id.clone(),
                    repo: h.repository.clone(),
                    items,
                    at,
                },
                revisions,
                run_id: run.id.clone(),
                computer: run.computer.clone(),
                steps: BTreeMap::new(),
            });
        group.identity.at = group.identity.at.max(at);
        let receipt = Attempt {
            number: h.attempt,
            record: Some(record),
        };
        group
            .steps
            .entry(step)
            .and_modify(|prior| prior.join(&receipt))
            .or_insert(receipt);
    }
    let fallback = if groups.is_empty() {
        run.batch
            .filter(|batch| batch.at <= now)
            .map(|identity| Candidate {
                identity,
                revisions: Vec::new(),
                run_id: run.id,
                computer: run.computer,
                steps: BTreeMap::new(),
            })
    } else {
        None
    };
    groups.into_values().chain(fallback)
}

impl Candidate {
    /// Join duplicate views of the very same writer and ordered item revisions.
    fn join(&mut self, other: Self) {
        self.identity.at = self.identity.at.max(other.identity.at);
        for (step, receipt) in other.steps {
            self.steps
                .entry(step)
                .and_modify(|prior| prior.join(&receipt))
                .or_insert(receipt);
        }
    }

    /// Prefer the latest recorded admission for a batch that was placed again.
    fn rank(&self) -> (bool, i64, i64, &str) {
        let admission = self
            .get(Step::Admission)
            .and_then(|row| utc(&row.header.time));
        (
            admission.is_some(),
            admission.unwrap_or(self.identity.at),
            self.identity.at,
            &self.run_id,
        )
    }

    /// Read only a receipt whose latest attempt has a single value.
    fn get(&self, step: Step) -> Option<&ChainRecord> {
        self.steps.get(&step)?.record.as_ref()
    }

    /// An old vote or landing row cannot prove the latest writer head.
    fn proves_head(&self, recorded: &str) -> bool {
        !self.steps.contains_key(&Step::Write)
            || matches!(self.get(Step::Write).map(|row| &row.evidence),
                Some(Evidence::Write(write)) if write.head.as_deref() == Some(recorded))
    }

    /// Prefer the queue's state for the same PR and head, leaving a stale queue row unused.
    fn landing(&self) -> Option<&ChainRecord> {
        let handoff = self
            .get(Step::Landing)
            .filter(|record| match &record.evidence {
                Evidence::Landing(landing) => self.proves_head(&landing.reviewed_head),
                _ => false,
            });
        self.get(Step::LandingQueue)
            .filter(|record| match &record.evidence {
                Evidence::Landing(queue) => {
                    self.proves_head(&queue.reviewed_head)
                        && handoff.is_none_or(|writer| match &writer.evidence {
                            Evidence::Landing(landing) => {
                                landing.number == queue.number
                                    && landing.reviewed_head == queue.reviewed_head
                            }
                            _ => false,
                        })
                }
                _ => false,
            })
            .or(handoff)
    }

    /// Select each stage independently, so a later receipt cannot fill an earlier gap.
    fn row(self, now: i64) -> Batch {
        let stage = |step, row| milestone(step, row);
        let vote = self
            .get(Step::Vote)
            .filter(|record| match &record.evidence {
                Evidence::Vote(vote) => self.proves_head(&vote.head),
                _ => false,
            });
        let steps = [
            stage(Stage::Pick, self.get(Step::Pick)),
            stage(Stage::Admission, self.get(Step::Admission)),
            stage(Stage::Write, self.get(Step::Write)),
            stage(Stage::Review, vote),
            stage(Stage::Land, self.landing()),
            stage(Stage::Install, self.get(Step::Install)),
            stage(Stage::Close, self.get(Step::Outcome)),
            Milestone {
                state: Status::Done,
                at: Some(now),
                link: Some(DATA_LINK.into()),
                ..milestone(Stage::Shown, None)
            },
        ];
        Batch {
            id: self.identity.id,
            repository: self.identity.repo,
            computer: self.computer,
            items: self.identity.items,
            updated_at: self.identity.at,
            steps,
        }
    }
}

#[cfg(test)]
#[path = "batches_tests.rs"]
mod tests;
