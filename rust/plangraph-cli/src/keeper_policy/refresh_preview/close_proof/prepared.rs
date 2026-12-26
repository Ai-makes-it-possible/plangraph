mod live;

use crate::{
    ci_watch::github,
    close_proof::{
        points,
        source::{MainPin, Source},
        watch_seconds, Acceptance, Check, Item, Proofs,
    },
    deploy_manifest::stamp::object_id,
    host_sync::release::{fleet, AcceptanceReceipt},
};
use chrono::DateTime;
use pg_worker_core::{
    hosts::HostRegistry,
    run::chain_record::{ChainRecord, Install, LandingQueue, Vote},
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
    pub merge: String,
    pub reviewed: bool,
}

pub(in super::super) struct Catalog {
    state: PathBuf,
    landings: BTreeMap<String, Vec<Landing>>,
    unreadable: bool,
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
    pub(crate) failed: bool,
    install: Option<ChainRecord<Install>>,
    vote: Option<ChainRecord<Vote>>,
    receipt: Option<AcceptanceReceipt>,
    main: Option<MainPin>,
}

impl Catalog {
    pub fn has_landing(&self, key: &str) -> bool {
        self.landings.contains_key(key)
    }

    /// Index the controller's protected run copies, and fetch current receipts outside the lock.
    pub fn read(state: PathBuf, registry: Option<&Path>, need_receipts: bool) -> Self {
        let mut catalog = Self {
            state,
            landings: BTreeMap::new(),
            unreadable: false,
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
        match fs::read_dir(catalog.state.join("runs")) {
            Ok(dirs) => {
                for dir in dirs {
                    let Ok(dir) = dir else {
                        catalog.unreadable = true;
                        continue;
                    };
                    let name = dir.file_name();
                    let Some(writer) = name.to_str() else {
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
                        Err(_) => catalog.unreadable = true,
                    }
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => catalog.unreadable = true,
        }
        catalog
    }

    pub fn prepare(
        &self,
        row: Value,
        repo: Option<&Path>,
        fallback: Option<&LegacyLanding>,
        named_hosts: BTreeSet<String>,
        verify_decision: bool,
    ) -> Prepared {
        let mut prepared = Prepared {
            row,
            state: self.state.clone(),
            landing: None,
            install: None,
            vote: None,
            receipt: None,
            main: None,
            plan: Ok(None),
            proofs: Proofs {
                verified_decision: verify_decision,
                ..Proofs::default()
            },
            details: Vec::new(),
            failed: false,
        };
        if let Err(reason) = self.fill(&mut prepared, repo, fallback, named_hosts) {
            prepared.plan = Err(reason);
        }
        prepared
    }

    /// Pin the current declaration, landing, reports and installation evidence.
    fn fill(
        &self,
        p: &mut Prepared,
        repo: Option<&Path>,
        fallback: Option<&LegacyLanding>,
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
        let Some(repo) = repo else {
            // An owner decision is verified by the decision write itself. It has no source tree.
            if p.proofs.verified_decision
                && matches!(item.kind, "decision" | "question")
                && declared == ["decision"]
            {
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
        p.plan = Ok(source.plan(main, key)?);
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
        let Some(candidates) = self.landings.get(key) else {
            if self.unreadable {
                return Err("landing records are unreadable".into());
            }
            if let Some(fallback) =
                fallback.filter(|row| object_id(&row.merge) && source.contains(&row.merge, main))
            {
                let repository =
                    github::repository(&source.git(&["remote", "get-url", "origin"])?)?;
                set_merge(
                    p,
                    &item,
                    &source,
                    &repository,
                    (&fallback.merge, main),
                    None,
                );
                p.proofs.reviewed = fallback.reviewed;
                self.live(p, key, (&repository, &fallback.merge, 0, 0), &source)?;
            }
            if !p.proofs.merged {
                p.details.push("merge commit unavailable".into());
            }
            return Ok(());
        };
        let repository = github::repository(&source.git(&["remote", "get-url", "origin"])?)?;
        let mut matching = candidates.iter().filter(|record| {
            record.common.repository.eq_ignore_ascii_case(&repository)
                && record
                    .step
                    .0
                    .merge_commit
                    .as_deref()
                    .is_some_and(|merge| source.contains(merge, main))
        });
        let Some(landing) = matching.next() else {
            return Err("landing is absent from current main".into());
        };
        if matching.next().is_some() {
            return Err("several merged landings name this item".into());
        }
        let step = &landing.step.0;
        let merge = step
            .merge_commit
            .as_deref()
            .ok_or("landing has no merge commit")?;
        p.landing = Some(landing.clone());
        p.proofs.review_required = row["review_tier"] != "none";
        let writer = &landing.common.writer_run_id;
        set_merge(
            p,
            &item,
            &source,
            &repository,
            (merge, main),
            step.merge_run_id,
        );
        p.vote = optional(
            ChainRecord::read(&p.state, writer),
            "vote record is unreadable",
        )?;
        p.proofs.reviewed = p.vote.as_ref().is_some_and(|vote| {
            same_batch(&landing.common, &vote.common)
                && super::vote::covers(&source, &vote.step, &step.reviewed_head)
        });
        p.install = optional(
            ChainRecord::read(&p.state, writer),
            "install journal is unreadable",
        )?;
        let changed = source.git(&[
            "diff",
            "--name-only",
            "--no-renames",
            &format!("{merge}^"),
            merge,
            "--",
        ])?;
        let merged_at = step
            .merge_time
            .as_deref()
            .and_then(|stamp| DateTime::parse_from_rfc3339(stamp).ok())
            .and_then(|stamp| u64::try_from(stamp.timestamp_millis()).ok())
            .ok_or("merge time is unreadable")?;
        self.live(
            p,
            key,
            (&repository, merge, merged_at, watch_seconds(&changed)),
            &source,
        )?;
        Ok(())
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
            landing: Some(landing),
            state,
            failed: false,
            install: Some(install),
            vote: None,
            receipt: None,
            main: None,
        }
    }

    /// Compare exact records and the local activation again without running a command.
    pub fn current(&self, row: &Value) -> bool {
        self.row.as_object().is_some_and(|original| {
            original
                .iter()
                .all(|(key, value)| row.get(key) == Some(value))
        }) && self.main.as_ref().is_none_or(MainPin::current)
            && self.receipt.as_ref().is_none_or(AcceptanceReceipt::current)
            && self.landing.as_ref().is_none_or(|landing| {
                let writer = &landing.common.writer_run_id;
                Landing::read(&self.state, writer).is_ok_and(|current| current == *landing)
                    && optional::<Install>(ChainRecord::read(&self.state, writer), "unreadable")
                        .is_ok_and(|current| current == self.install)
                    && optional::<Vote>(ChainRecord::read(&self.state, writer), "unreadable")
                        .is_ok_and(|current| current == self.vote)
            })
    }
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

/// Bind the landing to CI and the reports that prove named tests.
fn set_merge(
    p: &mut Prepared,
    item: &Item<'_>,
    source: &Source<'_>,
    repository: &str,
    revisions: (&str, &str),
    run: Option<u64>,
) {
    p.proofs.merged = true;
    p.proofs.ci_run = source.merge_run(repository, revisions.0, run);
    if let Ok(Some(plan)) = &p.plan {
        let (tests, missing) = source.tests(repository, revisions, p.proofs.ci_run, plan, item);
        p.proofs.later_test_runs.extend(
            tests
                .iter()
                .map(|test| test.run)
                .filter(|id| Some(*id) != p.proofs.ci_run),
        );
        p.proofs.tests = tests;
        p.details.extend(missing);
    }
    if p.proofs.ci_run.is_none() {
        p.details.push("green merge run unavailable".into());
    }
}
