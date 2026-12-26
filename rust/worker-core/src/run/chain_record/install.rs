use super::{id, object_id, words, Common, Step};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Passed,
    Failed,
    Unclear,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Observation {
    pub answer: Answer,
    pub observed_at_ms: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct GoalAnswers {
    pub initial_pass_ms: Option<u64>,
    pub latest: Observation,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstallEntry {
    pub key: String,
    pub computer: String,
    pub merge_commit: String,
    pub contains_merge: bool,
    pub activation: String,
    pub revision: String,
    pub activated_at_ms: u64,
    pub acceptance_digest: String,
    pub answers: BTreeMap<String, GoalAnswers>,
    pub watch_start_ms: Option<u64>,
    pub watch_end_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Install {
    pub entries: Vec<InstallEntry>,
}

impl Step for Install {
    const FILE: &'static str = "install.json";

    /// Each received entry belongs to one item and one activation on the reporting computer.
    fn valid(&self, common: &Common) -> bool {
        let mut identities = BTreeSet::new();
        !self.entries.is_empty()
            && self.entries.iter().all(|entry| {
                common.items.iter().any(|item| item.key == entry.key)
                    && identities.insert((&entry.key, &entry.computer, &entry.activation))
                    && id(&entry.computer)
                    && id(&entry.activation)
                    && object_id(&entry.merge_commit)
                    && object_id(&entry.revision)
                    && entry.acceptance_digest.len() == 64
                    && object_id(&entry.acceptance_digest)
                    && entry.activated_at_ms > 0
                    && entry.valid_answers()
            })
    }
}

impl InstallEntry {
    /// Reject times before this activation and watch endings without a watch start.
    fn valid_answers(&self) -> bool {
        self.watch_start_ms
            .is_none_or(|start| start > self.activated_at_ms)
            && self
                .watch_end_ms
                .is_none_or(|end| self.watch_start_ms.is_some_and(|start| end > start))
            && self.answers.iter().all(|(point, answers)| {
                words(point)
                    && answers.latest.observed_at_ms > self.activated_at_ms
                    && answers.initial_pass_ms.is_none_or(|at| {
                        at > self.activated_at_ms && at <= answers.latest.observed_at_ms
                    })
            })
    }

    /// Compute the checks due now, keeping an unclear check eligible for the next tick.
    pub fn due<'a>(&self, goals: &[&'a str], now_ms: u64, watch_secs: u64) -> Vec<&'a str> {
        if self.failed()
            || self.watch_end_ms.is_some()
            || !self.contains_merge
            || now_ms <= self.activated_at_ms
        {
            return Vec::new();
        }
        let deadline = self.deadline(watch_secs);
        goals
            .iter()
            .copied()
            .filter(|goal| {
                let Some(answers) = self.answers.get(*goal) else {
                    return true;
                };
                if answers.initial_pass_ms.is_none() {
                    return true;
                }
                deadline.is_some_and(|end| now_ms >= end && !passed_at_or_after(answers, end))
            })
            .collect()
    }

    /// Apply a due answer. The first failure requests an incident and remains terminal for this activation.
    pub fn observe(
        &mut self,
        goal: &str,
        answer: Answer,
        now_ms: u64,
        goals: &[&str],
        watch_secs: u64,
    ) -> bool {
        if !self.due(goals, now_ms, watch_secs).contains(&goal)
            || self
                .answers
                .get(goal)
                .is_some_and(|seen| seen.latest.observed_at_ms >= now_ms)
        {
            return false;
        }
        let latest = Observation {
            answer,
            observed_at_ms: now_ms,
        };
        let record = self.answers.entry(goal.to_owned()).or_insert(GoalAnswers {
            initial_pass_ms: None,
            latest,
        });
        record.latest = latest;
        if answer == Answer::Failed {
            return true;
        }
        if answer == Answer::Passed {
            record.initial_pass_ms.get_or_insert(now_ms);
        }
        if self.watch_start_ms.is_none()
            && goals.iter().all(|goal| {
                self.answers
                    .get(*goal)
                    .is_some_and(|seen| seen.initial_pass_ms.is_some())
            })
        {
            self.watch_start_ms = Some(now_ms);
        }
        if self.deadline(watch_secs).is_some_and(|end| {
            goals.iter().all(|goal| {
                self.answers
                    .get(*goal)
                    .is_some_and(|seen| passed_at_or_after(seen, end))
            })
        }) {
            self.watch_end_ms = Some(now_ms);
        }
        false
    }

    /// Check the whole window and this goal's initial and end observations.
    pub fn proves(&self, goal: &str, merged_at_ms: u64, now_ms: u64, watch_secs: u64) -> bool {
        if !self.contains_merge || self.failed() || !self.valid_answers() {
            return false;
        }
        let (Some(start), Some(deadline), Some(end), Some(answers)) = (
            self.watch_start_ms,
            self.deadline(watch_secs),
            self.watch_end_ms,
            self.answers.get(goal),
        ) else {
            return false;
        };
        end >= deadline
            && end <= now_ms
            && answers
                .initial_pass_ms
                .is_some_and(|at| at > merged_at_ms && at <= start)
            && passed_at_or_after(answers, deadline)
            && answers.latest.observed_at_ms <= end
    }

    /// A failed observation keeps the watch open for this installation.
    fn failed(&self) -> bool {
        self.answers
            .values()
            .any(|seen| seen.latest.answer == Answer::Failed)
    }

    /// The window begins when the current installation has an initial pass for every goal.
    fn deadline(&self, watch_secs: u64) -> Option<u64> {
        self.watch_start_ms?
            .checked_add(watch_secs.checked_mul(1000)?)
    }
}

/// A completed end check is a pass observed in the due phase of the watch.
fn passed_at_or_after(answers: &GoalAnswers, end: u64) -> bool {
    answers.latest.answer == Answer::Passed && answers.latest.observed_at_ms >= end
}
