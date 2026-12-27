//! Acceptance observations on an install receipt.
use super::{commit_id, directory, nonblank, Activation, Common, GoalAnswer, Install, Step};
use crate::redact::redact;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
struct Observation {
    initial_pass_ms: Option<u64>,
    latest_at_ms: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct Watch {
    key: String,
    merge_commit: String,
    activated_at_ms: u64,
    observations: BTreeMap<String, Observation>,
}

impl Step for Install {
    const FILE: &'static str = "install.json";
    const GOOD: &'static [&'static str] = &["installed"];

    /// Watched entries must bind one item and activation to checked observation times.
    fn valid(&self, common: &Common) -> bool {
        let mut identities = BTreeSet::new();
        self.computer().is_some()
            && self.entries.iter().all(|entry| {
                entry.watch.as_ref().is_none_or(|watch| {
                    common.items.iter().any(|item| item.key == watch.key)
                        && identities.insert((&watch.key, &entry.computer, &entry.activation))
                        && nonblank(&entry.activation)
                        && commit_id(&watch.merge_commit)
                        && commit_id(&entry.revision)
                        && entry.acceptance_digest.len() == 64
                        && commit_id(&entry.acceptance_digest)
                        && entry.valid_watch(watch)
                })
            })
    }
}

impl Install {
    /// Return the canonical computer named by every entry of this receipt.
    pub(super) fn computer(&self) -> Option<&str> {
        let computer = self.entries.first()?.computer.as_str();
        (crate::hosts::valid_id(computer)
            && self.entries.iter().all(|entry| entry.computer == computer))
        .then_some(computer)
    }
}

impl Activation {
    /// Start recording observations for an item on the current activation.
    pub fn watched(
        key: String,
        merge_commit: String,
        computer: String,
        activation: String,
        revision: String,
        activated_at_ms: u64,
        acceptance_digest: String,
    ) -> Self {
        Self {
            computer,
            contains_merge_commit: true,
            activation,
            revision,
            acceptance_digest,
            answers: BTreeMap::new(),
            watch_start: DateTime::UNIX_EPOCH,
            watch_end: DateTime::UNIX_EPOCH,
            watch: Some(Watch {
                key,
                merge_commit,
                activated_at_ms,
                observations: BTreeMap::new(),
            }),
        }
    }

    /// Identify the item this activation is watching.
    pub fn item_key(&self) -> Option<&str> {
        self.watch.as_ref().map(|watch| watch.key.as_str())
    }

    /// Identify the merge this activation contains.
    pub fn merge_commit(&self) -> Option<&str> {
        self.watch.as_ref().map(|watch| watch.merge_commit.as_str())
    }

    /// Read the activation clock bound to the observations.
    pub fn activated_at_ms(&self) -> Option<u64> {
        self.watch.as_ref().map(|watch| watch.activated_at_ms)
    }

    /// Return the watch start once all goals have passed once.
    pub fn watch_start_ms(&self) -> Option<u64> {
        observed_ms(self.watch_start)
    }

    /// Return the watch end once all goals have passed again.
    pub fn watch_end_ms(&self) -> Option<u64> {
        observed_ms(self.watch_end)
    }

    /// Resume a watch if a longer window is required by another landing.
    pub fn extend_watch(&mut self, watch_secs: u64) {
        if self
            .watch_end_ms()
            .zip(self.deadline(watch_secs))
            .is_some_and(|(end, deadline)| end < deadline)
        {
            self.watch_end = DateTime::UNIX_EPOCH;
        }
    }

    /// Require one authenticated time for each answer and consistent watch milestones.
    fn valid_watch(&self, watch: &Watch) -> bool {
        watch.activated_at_ms > 0
            && self.watch_start >= DateTime::UNIX_EPOCH
            && self.watch_end >= DateTime::UNIX_EPOCH
            && self
                .watch_start_ms()
                .is_none_or(|start| start > watch.activated_at_ms)
            && self
                .watch_end_ms()
                .is_none_or(|end| self.watch_start_ms().is_some_and(|start| end > start))
            && self.answers.keys().eq(watch.observations.keys())
            && watch.observations.iter().all(|(point, observation)| {
                nonblank(point)
                    && point.len() <= 8192
                    && redact(point) == *point
                    && observation.latest_at_ms > watch.activated_at_ms
                    && observation.initial_pass_ms.is_none_or(|at| {
                        at > watch.activated_at_ms && at <= observation.latest_at_ms
                    })
            })
    }

    /// Compute the checks due now, keeping an unclear check eligible for the next tick.
    pub fn due<'a>(&self, goals: &[&'a str], now_ms: u64, watch_secs: u64) -> Vec<&'a str> {
        let Some(watch) = &self.watch else {
            return Vec::new();
        };
        if self.failed()
            || self.watch_end_ms().is_some()
            || !self.contains_merge_commit
            || now_ms <= watch.activated_at_ms
        {
            return Vec::new();
        }
        let deadline = self.deadline(watch_secs);
        goals
            .iter()
            .copied()
            .filter(|goal| {
                watch.observations.get(*goal).is_none_or(|observation| {
                    observation.initial_pass_ms.is_none()
                        || deadline.is_some_and(|end| now_ms >= end && !self.passed_at(goal, end))
                })
            })
            .collect()
    }

    /// Apply a due answer. The first failure requests an incident and remains terminal.
    pub fn observe(
        &mut self,
        goal: &str,
        answer: GoalAnswer,
        now_ms: u64,
        goals: &[&str],
        watch_secs: u64,
    ) -> bool {
        if !self.due(goals, now_ms, watch_secs).contains(&goal) {
            return false;
        }
        let (Some(watch), Some(now)) = (
            self.watch.as_mut(),
            i64::try_from(now_ms)
                .ok()
                .and_then(DateTime::from_timestamp_millis),
        ) else {
            return false;
        };
        let observation = watch
            .observations
            .entry(goal.into())
            .or_insert(Observation {
                initial_pass_ms: None,
                latest_at_ms: 0,
            });
        if observation.latest_at_ms >= now_ms {
            return false;
        }
        observation.latest_at_ms = now_ms;
        self.answers.insert(goal.into(), answer);
        if answer == GoalAnswer::Failed {
            return true;
        }
        if answer == GoalAnswer::Passed {
            observation.initial_pass_ms.get_or_insert(now_ms);
        }
        if self.watch_start_ms().is_none()
            && goals
                .iter()
                .all(|goal| self.initial_pass_ms(goal).is_some())
        {
            self.watch_start = now;
        }
        if self
            .deadline(watch_secs)
            .is_some_and(|end| goals.iter().all(|goal| self.passed_at(goal, end)))
        {
            self.watch_end = now;
        }
        false
    }

    /// Check the whole window and this goal's initial and end observations.
    pub fn proves(&self, goal: &str, merged_at_ms: u64, now_ms: u64, watch_secs: u64) -> bool {
        let (Some(watch), Some(start), Some(deadline), Some(end)) = (
            &self.watch,
            self.watch_start_ms(),
            self.deadline(watch_secs),
            self.watch_end_ms(),
        ) else {
            return false;
        };
        self.contains_merge_commit
            && !self.failed()
            && self.valid_watch(watch)
            && end >= deadline
            && end <= now_ms
            && self
                .initial_pass_ms(goal)
                .is_some_and(|at| at > merged_at_ms && at <= start)
            && self.passed_at(goal, deadline)
            && self.latest_at_ms(goal).is_some_and(|at| at <= end)
    }

    /// A failed observation keeps the watch open for this installation.
    pub fn failed(&self) -> bool {
        self.answers
            .values()
            .any(|answer| *answer == GoalAnswer::Failed)
    }

    /// Return the first pass time for a goal in this watch.
    pub fn initial_pass_ms(&self, goal: &str) -> Option<u64> {
        self.watch.as_ref()?.observations.get(goal)?.initial_pass_ms
    }

    /// Return the time the current answer was observed.
    fn latest_at_ms(&self, goal: &str) -> Option<u64> {
        Some(self.watch.as_ref()?.observations.get(goal)?.latest_at_ms)
    }

    /// The window begins when the current installation has an initial pass for every goal.
    fn deadline(&self, watch_secs: u64) -> Option<u64> {
        self.watch_start_ms()?
            .checked_add(watch_secs.checked_mul(1000)?)
    }

    /// A completed end check is a pass observed in the due phase.
    fn passed_at(&self, goal: &str, end: u64) -> bool {
        self.answers.get(goal) == Some(&GoalAnswer::Passed)
            && self.latest_at_ms(goal).is_some_and(|at| at >= end)
    }
}

/// The epoch encodes an unset milestone while preserving the original timestamp fields.
fn observed_ms(stamp: DateTime<Utc>) -> Option<u64> {
    u64::try_from(stamp.timestamp_millis())
        .ok()
        .filter(|at| *at > 0)
}

/// Locate the lock for the single incident raised by a failed install watch.
pub fn watch_incident_lock(state: &Path, run: &str) -> io::Result<PathBuf> {
    Ok(directory(state, run)?.join(".watch-incident.lock"))
}
