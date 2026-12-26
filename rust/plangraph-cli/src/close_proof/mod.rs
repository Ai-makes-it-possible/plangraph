//! Parse and evaluate the checked evidence for an item's current done criteria.
mod acceptance;
mod acceptance_inventory;
mod points;
pub(crate) mod source;
mod source_report;

pub use acceptance::{Acceptance, Check, LiveCommand, NamedTest};
pub use points::{points, Point, PointKind};
pub use source::named_test;

use crate::feeder::{Env, SlowKeeper, Transport};
use chrono::{DateTime, Utc};
use pg_worker_core::redact::redact;
use pg_worker_core::run::chain_record::{ChainRecord, InstallEntry, LandingQueue};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

pub struct Item<'a> {
    pub key: &'a str,
    pub kind: &'a str,
    pub done: &'a str,
    pub evidence_kinds: &'a [String],
}

impl Item<'_> {
    /// An ordinary question accepts its authenticated answer as decision evidence.
    pub(crate) fn accepts_decision(&self) -> bool {
        (self.kind == "question" && self.evidence_kinds == ["any"])
            || (matches!(self.kind, "question" | "decision") && self.evidence_kinds == ["decision"])
    }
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
    pub merge_ci_required: bool,
    pub reviewed: bool,
    pub review_required: bool,
    pub verified_decision: bool,
    pub tests: Vec<TestProof>,
    pub later_test_runs: BTreeSet<u64>,
    pub live: Vec<LiveEvidence>,
    pub required_installs: BTreeSet<String>,
    pub current_installs: BTreeSet<String>,
    pub research_files: BTreeMap<String, String>,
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
        if self.verified_decision && item.accepts_decision() && plan.is_none() {
            return Ok(());
        }
        let current = points(item.done);
        let mut missing: Vec<String> = self
            .required_installs
            .difference(&self.current_installs)
            .map(|computer| format!("installation on {computer}"))
            .collect();
        if self.review_required && !self.reviewed {
            missing.push("reviewed outside every writer family".into());
        }
        if self.merge_ci_required && self.ci_run.is_none() {
            missing.push("CI green for every merge".into());
        }
        let plan = plan.filter(|plan| plan.for_item(item).is_ok());
        if current.is_empty() {
            missing.push("done criteria".into());
        }
        for point in current {
            let proved = if item.kind == "research" && matches!(point.kind, PointKind::Goal) {
                self.research_files.contains_key(point.words)
            } else {
                self.proves(&point, item.key, plan)
            };
            if !proved {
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
                let Some(plan) = plan.filter(|_| self.merged) else {
                    return false;
                };
                match plan.check(point.words) {
                    Some(Check::Test(test)) => self.test_run(point.words, plan, test).is_some(),
                    Some(Check::Live(live)) if self.ci_run.is_some() => {
                        live.computers.iter().all(|computer| {
                            let mut matched = self
                                .live
                                .iter()
                                .filter(|proof| proof.receipt_computer == *computer);
                            matched
                                .next()
                                .is_some_and(|proof| proof.proves(key, point.words, plan.digest()))
                                && matched.next().is_none()
                        })
                    }
                    _ => false,
                }
            }
        }
    }

    /// Identify the verified report that proves this exact test declaration.
    pub(crate) fn test_run(&self, point: &str, plan: &Acceptance, test: &NamedTest) -> Option<u64> {
        self.tests
            .iter()
            .find(|proof| {
                (Some(proof.run) == self.ci_run || self.later_test_runs.contains(&proof.run))
                    && &proof.test == test
                    && proof.point == point
                    && proof.acceptance_digest == plan.digest()
            })
            .map(|proof| proof.run)
    }
}

/// A recorded landing with the commit and clock used to choose the watch anchor.
#[derive(Clone, Copy)]
pub(crate) struct WatchLanding<'a> {
    pub record: &'a ChainRecord<LandingQueue>,
    pub merge: &'a str,
    pub merged_at_ms: u64,
}

impl<'a> WatchLanding<'a> {
    /// Validate the commit and clock before selecting an installation to watch.
    pub fn read(record: &'a ChainRecord<LandingQueue>) -> Result<Self, String> {
        let landing = &record.step.0;
        let merge = landing
            .merge_commit
            .as_deref()
            .filter(|merge| crate::deploy_manifest::stamp::object_id(merge))
            .ok_or("landing merge is unreadable")?;
        let merged_at_ms = landing
            .merge_time
            .as_deref()
            .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
            .and_then(|stamp| u64::try_from(stamp.timestamp_millis()).ok())
            .ok_or("merge time is unreadable")?;
        Ok(Self {
            record,
            merge,
            merged_at_ms,
        })
    }

    /// Resolve equally dated landings by ancestry and duplicate records by PR number.
    pub fn later_than(self, prior: Self, source: &source::Source<'_>) -> Result<bool, String> {
        Ok(match self.merged_at_ms.cmp(&prior.merged_at_ms) {
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Less => false,
            std::cmp::Ordering::Equal if self.merge == prior.merge => {
                self.record.step.0.number > prior.record.step.0.number
            }
            std::cmp::Ordering::Equal => source.ancestry(prior.merge, self.merge)?,
        })
    }
}

/// Use a full day for the services that write and close the work.
pub(crate) fn watch_seconds(paths: &str) -> u64 {
    if paths.lines().any(|path| {
        path.starts_with("rust/pg-spawnd/")
            || path.starts_with("src/plangraph/spawner/")
            || path.starts_with("src/plangraph/keeper/")
            || path.strip_prefix("deploy/systemd/").is_some_and(|unit| {
                matches!(
                    unit,
                    "plangraph-keeper.service"
                        | "pg-spawnd-serve.service"
                        | "pg-feeder.service"
                        | "pg-feeder.timer"
                        | "plangraph-land-queue.service"
                        | "plangraph-land-queue.timer"
                        | "pg-merge-close.service"
                        | "pg-merge-close.timer"
                        | "pg-merge-close-continue.service"
                        | "pg-merge-close-continue.timer"
                )
            })
            || [
                "feeder",
                "keeper_policy",
                "land",
                "land_queue",
                "merge_close",
            ]
            .iter()
            .any(|module| {
                path.strip_prefix("rust/plangraph-cli/src/")
                    .is_some_and(|tail| {
                        tail == format!("{module}.rs") || tail.starts_with(&format!("{module}/"))
                    })
            })
    }) {
        86400
    } else {
        7200
    }
}

#[test]
fn landing_program_uses_a_full_day_watch() {
    assert_eq!(
        watch_seconds("rust/plangraph-cli/src/land_queue/mod.rs\n"),
        86400
    );
    assert_eq!(
        watch_seconds("rust/plangraph-cli/src/pull_requests.rs\n"),
        7200
    );
    assert_eq!(watch_seconds("src/plangraph/spawner/service.py\n"), 86400);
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
        eprintln!("usage: plangraph close-proof (points|run) KEY | validate-acceptance ROOT");
        return 2;
    };
    if verb == "validate-acceptance" {
        return acceptance_inventory::run(std::path::Path::new(key));
    }
    if !matches!(verb.as_str(), "points" | "run") || !crate::merge_close::named::qualified(key) {
        eprintln!("usage: plangraph close-proof (points|run) KEY");
        return 2;
    }
    let keeper = SlowKeeper {
        env,
        max_time_secs: 20,
    };
    let route = format!("show?key={}&fmt=json", key.replace(':', "%3A"));
    let output = keeper.call(&route, None).and_then(|reply| {
        let row = if reply["item"].is_object() {
            &reply["item"]
        } else {
            &reply
        };
        let done = row["done_criteria"]
            .as_str()
            .ok_or("item has no done text")?;
        if verb == "run" {
            if row["key"] != *key {
                return Err("unknown acceptance item".into());
            }
            let kinds: Vec<String> =
                serde_json::from_value(row["evidence_kinds"].clone()).unwrap_or_default();
            let item = Item {
                key,
                done,
                evidence_kinds: &kinds,
                kind: row["kind"].as_str().unwrap_or_default(),
            };
            let count = crate::host_sync::release::run_acceptance(&item)?;
            return Ok(format!("{key}: {count} due live checks recorded"));
        }
        serde_json::to_string_pretty(&points(done)).map_err(|error| error.to_string())
    });
    match output {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(error) => {
            eprintln!("close-proof: {}", redact(&error));
            1
        }
    }
}

#[test]
/// A Keeper service-only rollout still needs a full day of watch.
fn close_proof_regression_keeper_unit_watch() {
    assert_eq!(
        watch_seconds("deploy/systemd/plangraph-keeper.service\n"),
        86400
    );
}
