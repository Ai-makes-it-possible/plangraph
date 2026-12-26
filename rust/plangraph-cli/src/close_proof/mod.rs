//! Parse and evaluate the checked evidence for an item's current done criteria.
mod acceptance;
mod points;

pub use acceptance::{Acceptance, Check, LiveCommand, NamedTest};
pub use points::{points, Point, PointKind};

use crate::feeder::{Env, SlowKeeper, Transport};
use chrono::{DateTime, Utc};
use pg_worker_core::redact::redact;
use pg_worker_core::run::chain_record::InstallEntry;
use serde::Serialize;
use std::collections::BTreeSet;

pub struct Item<'a> {
    pub key: &'a str,
    pub kind: &'a str,
    pub done: &'a str,
    pub evidence_kinds: &'a [String],
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Refusal(pub Vec<String>);

#[derive(Debug, PartialEq, Eq)]
pub enum Disposition {
    Admit,
    WouldRefuse(Refusal),
    Refuse(Refusal),
}

impl std::fmt::Display for Refusal {
    /// Name every unproven point on one line for Keeper and merge-close.
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "proof_missing: {}", self.0.join("; "))
    }
}

/// A test verified on main and observed passing in the merge run or a later run of main.
pub struct TestProof {
    pub test: NamedTest,
    pub run: u64,
    pub point: String,
    pub acceptance_digest: String,
}

/// An install entry paired with the current authenticated receipt and pinned landing.
pub struct LiveEvidence {
    pub receipt_computer: String,
    pub receipt_activation: String,
    pub receipt_revision: String,
    pub merge_commit: String,
    pub merged_at_ms: u64,
    pub observed_at_ms: u64,
    pub watch_secs: u64,
    pub incident_during_watch: bool,
    pub install: InstallEntry,
}

/// Facts prepared by evidence readers before entering a Keeper write.
#[derive(Default)]
pub struct Proofs {
    pub merged: bool,
    pub ci_run: Option<u64>,
    pub reviewed: bool,
    pub verified_decision: bool,
    pub tests: Vec<TestProof>,
    pub live: Vec<LiveEvidence>,
    pub required_installs: BTreeSet<String>,
    pub current_installs: BTreeSet<String>,
}

impl Proofs {
    /// Apply the same decision in enforcement and during the bounded rollout shadow.
    pub fn close_proof(
        &self,
        item: &Item<'_>,
        plan: Option<&Acceptance>,
        shadow_until: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Disposition {
        match self.decide(item, plan) {
            Ok(()) => Disposition::Admit,
            Err(reason) if plan.is_none() && shadow_until.is_some_and(|until| now < until) => {
                Disposition::WouldRefuse(reason)
            }
            Err(reason) => Disposition::Refuse(reason),
        }
    }

    /// Require a verified proof for each current point, or the verified declared owner decision.
    pub fn decide(&self, item: &Item<'_>, plan: Option<&Acceptance>) -> Result<(), Refusal> {
        if self.verified_decision
            && matches!(item.kind, "decision" | "question")
            && item.evidence_kinds == ["decision"]
            && plan.is_none()
        {
            return Ok(());
        }
        let current = points(item.done);
        let mut missing: Vec<String> = self
            .required_installs
            .difference(&self.current_installs)
            .map(|computer| format!("installation on {computer}"))
            .collect();
        let plan = plan.filter(|plan| plan.for_item(item).is_ok());
        if current.is_empty() {
            missing.push("done criteria".into());
        }
        for point in current {
            if !self.proves(&point, item.key, plan) {
                let words = redact(point.words)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if !missing.contains(&words) {
                    missing.push(words);
                }
            }
        }
        if missing.is_empty() {
            Ok(())
        } else {
            Err(Refusal(missing))
        }
    }

    /// Match the exact proof kind, declaration and current point text.
    fn proves(&self, point: &Point<'_>, key: &str, plan: Option<&Acceptance>) -> bool {
        match point.kind {
            PointKind::Merge => self.merged,
            PointKind::Ci => self.merged && self.ci_run.is_some(),
            PointKind::Review => self.merged && self.reviewed,
            _ => {
                let Some(plan) = plan.filter(|_| self.merged && self.ci_run.is_some()) else {
                    return false;
                };
                match plan.check(point.words) {
                    Some(Check::Test(test)) => self.tests.iter().any(|proof| {
                        proof.run != 0
                            && &proof.test == test
                            && proof.point == point.words
                            && proof.acceptance_digest == plan.digest()
                    }),
                    Some(Check::Live(live)) => live.computers.iter().all(|computer| {
                        let mut matched = self
                            .live
                            .iter()
                            .filter(|proof| proof.receipt_computer == *computer);
                        matched
                            .next()
                            .is_some_and(|proof| proof.proves(key, point.words, plan.digest()))
                            && matched.next().is_none()
                    }),
                    _ => false,
                }
            }
        }
    }
}

impl LiveEvidence {
    /// Bind the point to the current receipt, merge, acceptance file and clean watch.
    fn proves(&self, key: &str, point: &str, digest: &str) -> bool {
        let install = &self.install;
        install.key == key
            && install.computer == self.receipt_computer
            && install.activation == self.receipt_activation
            && install.revision == self.receipt_revision
            && install.merge_commit == self.merge_commit
            && install.acceptance_digest == digest
            && !self.incident_during_watch
            && install.proves(
                point,
                self.merged_at_ms,
                self.observed_at_ms,
                self.watch_secs,
            )
    }
}

/// Display Keeper's current done points or run due checks on this host.
pub fn run(env: &Env, args: &[String]) -> i32 {
    let [verb, key] = args else {
        eprintln!("usage: plangraph close-proof (points|run) KEY");
        return 2;
    };
    if !matches!(verb.as_str(), "points" | "run") || !crate::merge_close::named::qualified(key) {
        eprintln!("usage: plangraph close-proof (points|run) KEY");
        return 2;
    }
    if verb == "run" {
        return match crate::host_sync::release::run_acceptance(key) {
            Ok(count) => {
                println!("{key}: {count} due live checks recorded");
                0
            }
            Err(error) => {
                eprintln!("close-proof: {}", redact(&error));
                1
            }
        };
    }
    let keeper = SlowKeeper {
        env,
        max_time_secs: 20,
    };
    let route = format!("show?key={}", key.replace(':', "%3A"));
    let output = keeper.call(&route, None).and_then(|item| {
        let done = item["done_criteria"]
            .as_str()
            .ok_or("item has no done text")?;
        serde_json::to_string_pretty(&points(done)).map_err(|error| error.to_string())
    });
    match output {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(error) => {
            eprintln!("close-proof: {error}");
            1
        }
    }
}
