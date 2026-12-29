//! The eight stages published on Now from the receipts that still exist.
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

#[path = "batches_sources.rs"]
mod sources;
pub(crate) use sources::{read, UnmatchedRun};
#[path = "batches_steps.rs"]
mod steps;
use steps::Observation;

pub(crate) const WINDOW: i64 = 48 * 60 * 60;
pub(crate) const DATA_LINK: &str = "./batches.json";
const NOT_WRITTEN: &str = "The receipt has not been written yet.";
const UNREADABLE: &str = "The receipt is unreadable or invalid.";
const FOREIGN: &str = "The receipt belongs to a different owner.";

pub(crate) struct Run {
    id: String,
    computer: String,
    batch: Option<BatchIdentity>,
    started: Option<i64>,
    receipts: Vec<(Slot, Observation)>,
    gaps: BTreeMap<Slot, &'static str>,
}

struct BatchIdentity {
    id: String,
    repo: String,
    items: Vec<String>,
    at: i64,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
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

impl Stage {
    pub(crate) const ALL: [Self; 8] = [
        Self::Pick,
        Self::Admission,
        Self::Write,
        Self::Review,
        Self::Land,
        Self::Install,
        Self::Close,
        Self::Shown,
    ];
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Slot {
    Stage(Stage),
    Queue,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Done,
    Running,
    Waiting,
    Broken,
    Missing,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub(crate) struct Proof {
    pub line: String,
    pub link: Option<String>,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub(crate) struct Milestone {
    pub step: Stage,
    pub state: Status,
    pub at: Option<i64>,
    pub reason: Option<String>,
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proofs: Vec<Proof>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incident: Option<String>,
}

impl Milestone {
    /// A missing receipt supplies neither a time nor proof.
    fn missing(step: Stage, reason: &str) -> Self {
        Self {
            step,
            state: Status::Missing,
            at: None,
            reason: Some(reason.into()),
            link: None,
            proofs: vec![],
            incident: None,
        }
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Batch {
    pub id: String,
    #[serde(skip)]
    pub repository: String,
    pub computer: String,
    pub items: Vec<String>,
    pub updated_at: i64,
    pub steps: [Milestone; 8],
}

/// Project each batch once, attributed to the writer whose matching chain is selected.
pub(crate) fn project(runs: impl IntoIterator<Item = Run>, repo: &str, now: i64) -> Vec<Batch> {
    let mut writers = BTreeMap::<_, Candidate>::new();
    let candidates = runs.into_iter().filter_map(|run| candidate(run, now));
    for candidate in candidates.filter(|row| row.identity.repo.eq_ignore_ascii_case(repo)) {
        let key = (
            candidate.identity.id.clone(),
            candidate.run_id.clone(),
            candidate.computer.clone(),
        );
        if let Some(writer) = writers.get_mut(&key) {
            writer.join(candidate);
        } else {
            writers.insert(key, candidate);
        }
    }
    let mut eligible: Vec<_> = writers
        .into_values()
        .filter(|row| row.identity.at >= now.saturating_sub(WINDOW))
        .collect();
    eligible.sort_by(|a, b| b.rank().cmp(&a.rank()));
    let mut seen = BTreeSet::new();
    let mut rows: Vec<_> = eligible
        .into_iter()
        .filter(|row| seen.insert(row.identity.id.clone()))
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
    started: i64,
    run_id: String,
    computer: String,
    steps: BTreeMap<Slot, Attempt>,
    gaps: BTreeMap<Slot, &'static str>,
}

struct Attempt {
    number: u64,
    record: Option<Observation>,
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

/// Bind a run to its roster and collect current evidence in each stage.
fn candidate(run: Run, now: i64) -> Option<Candidate> {
    let owned = |record: &Observation| {
        record.common.writer_run_id == run.id
            && record
                .writer
                .as_ref()
                .is_none_or(|name| name == &run.computer)
    };
    let identity = run.batch.filter(|batch| batch.at <= now).or_else(|| {
        let common = &run
            .receipts
            .iter()
            .find(|(_, row)| owned(row) && row.common.time.timestamp() <= now)?
            .1
            .common;
        Some(BatchIdentity {
            id: common.batch_id.clone(),
            repo: common.repository.clone(),
            items: common.items.iter().map(|item| item.key.clone()).collect(),
            at: common.time.timestamp(),
        })
    })?;
    let mut candidate = Candidate {
        started: identity.at,
        identity,
        run_id: run.id.clone(),
        computer: run.computer.clone(),
        steps: BTreeMap::new(),
        gaps: run.gaps,
    };
    for (slot, row) in run.receipts {
        let common = &row.common;
        let at = common.time.timestamp();
        if at > now {
            continue;
        }
        if !owned(&row) {
            candidate.gaps.insert(slot, FOREIGN);
        } else if common.batch_id != candidate.identity.id
            || common.repository != candidate.identity.repo
            || !common
                .items
                .iter()
                .map(|item| &item.key)
                .eq(&candidate.identity.items)
        {
            candidate.gaps.insert(slot, UNREADABLE);
        } else {
            candidate.started = candidate.started.min(at);
            candidate.identity.at = candidate.identity.at.max(at);
            candidate.add(
                slot,
                Attempt {
                    number: common.attempt,
                    record: Some(row),
                },
            );
        }
    }
    if let Some(start) = run.started.filter(|at| *at <= now) {
        candidate.started = start;
    }
    Some(candidate)
}

impl Candidate {
    /// Join duplicate views of the same writer and batch.
    fn join(&mut self, other: Self) {
        self.identity.at = self.identity.at.max(other.identity.at);
        self.started = self.started.max(other.started);
        self.gaps.extend(other.gaps);
        for (slot, attempt) in other.steps {
            self.add(slot, attempt);
        }
    }

    /// Keep the newest receipt for the slot, subject to agreement between copies.
    fn add(&mut self, slot: Slot, attempt: Attempt) {
        self.steps
            .entry(slot)
            .and_modify(|prior| prior.join(&attempt))
            .or_insert(attempt);
    }

    /// Prefer the newest writer attempt, regardless of the stages it has reached.
    fn rank(&self) -> (i64, i64, &str) {
        (self.started, self.identity.at, &self.run_id)
    }

    /// Explain a stage absent from the selected writer attempt.
    fn missing(&self, stage: Stage) -> Milestone {
        let slots = [Slot::Stage(stage), Slot::Queue];
        let slots = &slots[..1 + usize::from(stage == Stage::Land)];
        let reason = slots.iter().find_map(|slot| {
            self.gaps.get(slot).copied().or_else(|| {
                self.steps
                    .contains_key(slot)
                    .then_some("The receipt does not match the current batch evidence.")
            })
        });
        Milestone::missing(stage, reason.unwrap_or(NOT_WRITTEN))
    }

    /// Read only a receipt whose latest attempt has a single value.
    fn get(&self, step: Slot) -> Option<&Observation> {
        self.steps.get(&step)?.record.as_ref()
    }

    /// Select receipts bound to the current write and show why evidence is missing.
    fn row(self, now: i64) -> Batch {
        let write_slot = Slot::Stage(Stage::Write);
        let write = self.get(write_slot);
        let has_write = self.steps.contains_key(&write_slot) || self.gaps.contains_key(&write_slot);
        let current_head = |row: &&Observation| {
            !has_write || write.is_some_and(|w| row.head.is_some() && row.head == w.head)
        };
        let find = |stage| self.get(Slot::Stage(stage));
        let handoff = find(Stage::Land).filter(current_head);
        let queue = self.get(Slot::Queue).filter(current_head);
        let landing = queue
            .filter(|row| handoff.is_none_or(|h| (h.pull, &h.head) == (row.pull, &row.head)))
            .or(handoff);
        let merge = landing
            .filter(|row| row.milestone.state == Status::Done)
            .and_then(|row| row.milestone.at);
        let after_merge = |row: &&Observation| {
            !has_write
                || write.zip(merge).is_some_and(|(w, at)| {
                    (w.common.time.timestamp()..=row.common.time.timestamp()).contains(&at)
                })
        };
        let steps = Stage::ALL.map(|stage| {
            let receipt = match stage {
                Stage::Land => landing,
                Stage::Review => find(stage).filter(current_head),
                Stage::Install | Stage::Close => find(stage).filter(after_merge),
                Stage::Shown => {
                    return Milestone {
                        state: Status::Done,
                        at: Some(now),
                        link: Some(DATA_LINK.into()),
                        reason: None,
                        ..Milestone::missing(stage, NOT_WRITTEN)
                    }
                }
                _ => find(stage),
            };
            receipt.map_or_else(|| self.missing(stage), |row| row.milestone.clone())
        });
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
