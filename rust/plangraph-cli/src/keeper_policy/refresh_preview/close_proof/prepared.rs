mod live;
mod merges;
#[cfg(test)]
#[path = "prepared_tests.rs"]
mod tests;

use crate::{
    ci_watch::github,
    close_proof::{
        points,
        source::{MainPin, Source},
        Acceptance, Check, Item, Proofs,
    },
    deploy_manifest::stamp::object_id,
    host_sync::release::{fleet, AcceptanceReceipt},
};
use chrono::{DateTime, Utc};
use pg_worker_core::{
    hosts::HostRegistry,
    run::{
        chain_record::{ChainRecord, Install, LandingQueue, Vote},
        record::{valid_run_id, RunRecord},
    },
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

type Landing = ChainRecord<LandingQueue>;

pub(in super::super) struct LegacyLanding {
    pub merges: Vec<String>,
    pub reviewed: bool,
}

pub(in super::super) struct Catalog {
    state: PathBuf,
    landings: BTreeMap<String, Vec<Landing>>,
    unreadable: BTreeSet<String>,
    receipts: BTreeMap<String, Option<Value>>,
    local: Option<String>,
}

pub(in super::super) struct Prepared {
    pub row: Value,
    pub plan: Result<Option<Acceptance>, String>,
    pub proofs: Proofs,
    pub details: Vec<String>,
    pub landing: Option<Landing>,
    pub state: PathBuf,
    preparation_error: Option<String>,
    landing_lookup_failed: bool,
    merge_commits: BTreeSet<String>,
    inactive_installs: Vec<String>,
    install: Option<ChainRecord<Install>>,
    checked_landings: Vec<(Landing, Option<ChainRecord<Vote>>)>,
    receipt: Option<AcceptanceReceipt>,
    main: Option<MainPin>,
}

impl Catalog {
    /// Index the controller's protected run copies, and fetch current receipts outside the lock.
    pub fn read(state: PathBuf, registry: Option<&Path>, need_receipts: bool) -> Self {
        let mut catalog = Self {
            state,
            landings: BTreeMap::new(),
            unreadable: BTreeSet::new(),
            receipts: BTreeMap::new(),
            local: None,
        };
        if let Some(registry) = registry.filter(|_| need_receipts) {
            catalog.local = HostRegistry::load(registry).ok().and_then(|registry| {
                registry
                    .resolve(&registry.self_host)
                    .map(|host| host.id.clone())
            });
            catalog.receipts = fleet::read(registry, Duration::from_secs(12)).unwrap_or_default();
        }
        if let Ok(dirs) = fs::read_dir(catalog.state.join("runs")) {
            for dir in dirs.filter_map(Result::ok) {
                let name = dir.file_name();
                let Some(writer) = name.to_str().filter(|id| valid_run_id(id)) else {
                    continue;
                };
                match Landing::read(&catalog.state, writer) {
                    Ok(record) if record.common.state == "merged" => {
                        for item in &record.common.items {
                            catalog
                                .landings
                                .entry(item.key.clone())
                                .or_default()
                                .push(record.clone());
                        }
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(_) => {
                        // Scope the failure by the owning run's independent metadata.
                        if let Ok(run) = RunRecord::read(&catalog.state, writer) {
                            catalog.unreadable.extend(
                                run.get("item_keys")
                                    .and_then(Value::as_array)
                                    .into_iter()
                                    .flatten()
                                    .chain(run.get("item_key"))
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned),
                            );
                        }
                    }
                }
            }
        }
        catalog
    }

    /// Prepare one item's evidence, retaining lookup failures alongside its row.
    pub fn prepare(
        &self,
        row: Value,
        repo: Option<&Path>,
        fallback: Result<Option<LegacyLanding>, String>,
        named_hosts: BTreeSet<String>,
        verify_decision: bool,
    ) -> Prepared {
        let mut prepared = Prepared {
            row,
            state: self.state.clone(),
            landing: None,
            install: None,
            checked_landings: Vec::new(),
            receipt: None,
            main: None,
            plan: Err("acceptance declaration was not read".into()),
            proofs: Proofs {
                verified_decision: verify_decision,
                ..Proofs::default()
            },
            details: Vec::new(),
            preparation_error: None,
            landing_lookup_failed: fallback.is_err(),
            merge_commits: BTreeSet::new(),
            inactive_installs: Vec::new(),
        };
        if let Err(reason) = self.fill(&mut prepared, repo, fallback, named_hosts) {
            if prepared.main.is_none() {
                prepared.plan = Err(reason.clone());
            }
            prepared.details.push(reason.clone());
            prepared.preparation_error = Some(reason);
        }
        prepared
    }

    /// Pin the current declaration, landing, reports and installation evidence.
    fn fill(
        &self,
        p: &mut Prepared,
        repo: Option<&Path>,
        fallback: Result<Option<LegacyLanding>, String>,
        named_hosts: BTreeSet<String>,
    ) -> Result<(), String> {
        let row = p.row.clone();
        let key = row["key"].as_str().ok_or("Keeper item is unavailable")?;
        let declared: Vec<String> =
            serde_json::from_value(row["evidence_kinds"].clone()).unwrap_or_default();
        let item = Item {
            key,
            kind: row["kind"].as_str().unwrap_or_default(),
            done: row["done_criteria"].as_str().unwrap_or_default(),
            evidence_kinds: &declared,
        };
        let owner_decision = p.proofs.verified_decision && item.accepts_decision();
        let Some(repo) = repo else {
            if owner_decision {
                p.plan = Ok(None);
                return Ok(());
            }
            return Err("item repository is unavailable".into());
        };
        let source = Source {
            repo,
            deadline: Instant::now() + Duration::from_secs(12),
        };
        let pin = source.main()?;
        let main = pin.revision().to_owned();
        p.main = Some(pin);
        let main = main.as_str();
        p.plan = source.plan(main, key);
        if let Err(reason) = &p.plan {
            return Err(reason.clone());
        }
        if let Ok(Some(plan)) = &p.plan {
            plan.for_item(&item)?;
            source.validate_plan(main, plan)?;
        }
        if item.kind == "research" {
            p.proofs.research_files = points(item.done)
                .into_iter()
                .filter_map(|point| {
                    source
                        .research_file(main, point.words)
                        .map(|path| (point.words.into(), path))
                })
                .collect();
        }
        p.proofs.required_installs = named_hosts;
        if let Ok(Some(plan)) = &p.plan {
            for point in points(item.done) {
                if let Some(Check::Live(live)) = plan.check(point.words) {
                    p.proofs
                        .required_installs
                        .extend(live.computers.iter().cloned());
                }
            }
        }
        let fallback = match fallback {
            Err(_) if owner_decision => None,
            other => other?,
        };
        self.prepare_merges(p, &item, &source, main, fallback.as_ref())
    }
}

impl Prepared {
    #[cfg(all(test, target_os = "linux"))]
    pub fn fixture(
        row: Value,
        plan: Acceptance,
        proofs: Proofs,
        state: PathBuf,
        landing: Landing,
        install: ChainRecord<Install>,
    ) -> Self {
        Self {
            row,
            plan: Ok(Some(plan)),
            proofs,
            details: Vec::new(),
            checked_landings: vec![(landing.clone(), None)],
            landing: Some(landing),
            state,
            install: Some(install),
            preparation_error: None,
            landing_lookup_failed: false,
            merge_commits: BTreeSet::new(),
            inactive_installs: Vec::new(),
            receipt: None,
            main: None,
        }
    }

    /// Report failures only from an authenticated install entry for the current watch.
    pub fn failed(&self) -> bool {
        use pg_worker_core::run::chain_record::Answer;
        self.proofs.live.iter().any(|proof| {
            proof
                .install
                .answers
                .values()
                .any(|answer| answer.latest.answer == Answer::Failed)
        })
    }

    /// Enforce when declaration lookup was inconclusive or the prepared evidence changed.
    pub fn disposition(
        &self,
        item: &Item<'_>,
        current: bool,
        shadow_until: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> crate::close_proof::Disposition {
        use crate::close_proof::{Disposition, Refusal};
        if !current {
            return Disposition::Refuse(Refusal(vec![
                "item, release receipt or chain evidence changed during close".into(),
            ]));
        }
        if !self.inactive_installs.is_empty() {
            return Disposition::Refuse(Refusal(self.inactive_installs.clone()));
        }
        let plan = match &self.plan {
            Ok(plan) => plan.as_ref(),
            Err(reason) => return Disposition::Refuse(Refusal(vec![reason.clone()])),
        };
        let shadow_until = shadow_until.filter(|_| self.allows_shadow());
        let Some(error) = &self.preparation_error else {
            return self.proofs.close_proof(item, plan, shadow_until, now);
        };
        let decision = self.proofs.decide(item, plan);
        if decision.is_ok()
            && self.proofs.verified_decision
            && item.accepts_decision()
            && plan.is_none()
        {
            return Disposition::Admit;
        }
        let reason = decision
            .err()
            .unwrap_or_else(|| Refusal(vec![error.clone()]));
        if shadow_until.is_some_and(|until| now < until) {
            Disposition::WouldRefuse(reason)
        } else {
            Disposition::Refuse(reason)
        }
    }

    /// Allow shadow only for a current tree without a declaration and a conclusive landing lookup.
    pub fn allows_shadow(&self) -> bool {
        !self.landing_lookup_failed
            && self.inactive_installs.is_empty()
            && matches!(self.plan, Ok(None))
            && self.main.as_ref().is_some_and(MainPin::current)
    }

    /// Compare exact records and the local activation again without running a command.
    pub fn current(&self, row: &Value) -> bool {
        [
            "key",
            "project",
            "kind",
            "done_criteria",
            "evidence_kinds",
            "review_tier",
            "state",
            "epoch",
            "round",
        ]
        .into_iter()
        .all(|key| self.row[key] == row[key])
            && proof_directives(&self.row).eq(proof_directives(row))
            && self.main.as_ref().is_none_or(MainPin::current)
            && self.receipt.as_ref().is_none_or(AcceptanceReceipt::current)
            && self.checked_landings.iter().all(|(landing, vote)| {
                let writer = &landing.common.writer_run_id;
                Landing::read(&self.state, writer).is_ok_and(|current| current == *landing)
                    && optional::<Vote>(ChainRecord::read(&self.state, writer), "unreadable")
                        .is_ok_and(|current| current == *vote)
            })
            && self.landing.as_ref().is_none_or(|landing| {
                optional::<Install>(
                    ChainRecord::read(&self.state, &landing.common.writer_run_id),
                    "unreadable",
                )
                .is_ok_and(|current| current == self.install)
            })
    }
}

/// Only deployment and repository directives in free text participate in proof.
fn proof_directives(row: &Value) -> impl Iterator<Item = &str> {
    ["description", "note"]
        .into_iter()
        .filter_map(|field| row[field].as_str())
        .flat_map(str::lines)
        .filter(|line| {
            let line = line.trim_start();
            line.starts_with("Merge-Repo:")
                || line
                    .get(..13)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Deploy-Hosts:"))
        })
}

fn optional<T: pg_worker_core::run::chain_record::Step>(
    record: std::io::Result<ChainRecord<T>>,
    message: &str,
) -> Result<Option<ChainRecord<T>>, String> {
    match record {
        Ok(record) => Ok(Some(record)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(message.into()),
    }
}

fn same_batch(
    a: &pg_worker_core::run::chain_record::Common,
    b: &pg_worker_core::run::chain_record::Common,
) -> bool {
    a.batch_id == b.batch_id && a.repository == b.repository && a.items == b.items
}
