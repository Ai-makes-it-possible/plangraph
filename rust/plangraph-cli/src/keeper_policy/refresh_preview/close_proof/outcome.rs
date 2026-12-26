use super::Prepared;
use crate::close_proof::{points, Check, PointKind, Refusal};
use chrono::{SecondsFormat, Utc};
use pg_worker_core::{
    redact::redact,
    run::chain_record::{ChainRecord, LandingQueue, Outcome, OutcomeEntry, ProofLine},
};
use std::{io::ErrorKind, path::PathBuf};

pub(in super::super) struct Publication {
    state: PathBuf,
    landing: ChainRecord<LandingQueue>,
    entry: OutcomeEntry,
    pub failed: bool,
}

impl Publication {
    pub fn from_prepared(p: &Prepared, refusal: Option<&Refusal>) -> Option<Self> {
        let landing = p.landing.clone()?;
        let key = p.row["key"].as_str()?;
        let merge = landing.step.0.merge_commit.as_deref()?;
        let mut proofs = Vec::new();
        if refusal.is_none() {
            for point in points(p.row["done_criteria"].as_str()?) {
                let (line, reference) = match point.kind {
                    PointKind::Merge => (
                        "merged on main".into(),
                        format!("landing-queue.json {merge}"),
                    ),
                    PointKind::Ci => (
                        "green merge run".into(),
                        format!("merge run {}", p.proofs.ci_run?),
                    ),
                    PointKind::Review => (
                        "review accepted".into(),
                        format!("vote.json {}", landing.step.0.reviewed_head),
                    ),
                    PointKind::Goal if p.proofs.research_files.contains_key(point.words) => (
                        "research artifact read on main".into(),
                        p.proofs.research_files[point.words].clone(),
                    ),
                    _ => {
                        let plan = p.plan.as_ref().ok()?.as_ref()?;
                        match plan.check(point.words)? {
                            Check::Test(test) => (
                                format!("test {} passed", test.name),
                                format!(
                                    "{} at workflow run {}",
                                    test.file,
                                    p.proofs.test_run(point.words, plan, test)?
                                ),
                            ),
                            Check::Live(live) => {
                                let answers = p
                                    .proofs
                                    .live
                                    .iter()
                                    .filter(|entry| {
                                        live.computers.contains(&entry.receipt_computer)
                                    })
                                    .map(|entry| {
                                        format!(
                                            "{} {} {}",
                                            entry.receipt_computer,
                                            entry.receipt_activation,
                                            entry.install.watch_end_ms.unwrap_or_default()
                                        )
                                    })
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                (
                                    "initial and final checks passed".into(),
                                    format!("install.json {answers}"),
                                )
                            }
                        }
                    }
                };
                proofs.push(ProofLine {
                    point: redact(point.words),
                    line,
                    reference,
                });
            }
        }
        let entry = OutcomeEntry {
            key: key.into(),
            state: if refusal.is_some() {
                "proof missing"
            } else {
                "done"
            }
            .into(),
            missing_goals: refusal.map_or_else(Vec::new, |reason| reason.0.clone()),
            proofs,
        };
        Some(Self {
            state: p.state.clone(),
            landing,
            entry,
            failed: p.failed(),
        })
    }

    pub fn key(&self) -> &str {
        &self.entry.key
    }

    pub fn expects_done(&self) -> bool {
        self.entry.state == "done"
    }

    pub fn incident(&self) -> String {
        format!(
            "Acceptance check failed during the install watch for batch {}.",
            self.landing.common.batch_id
        )
    }

    pub fn batch_keys(&self) -> impl Iterator<Item = &str> {
        self.landing
            .common
            .items
            .iter()
            .map(|item| item.key.as_str())
    }

    pub fn incident_lock(&self) -> Result<PathBuf, String> {
        pg_worker_core::run::record::run_dir(&self.state, &self.landing.common.writer_run_id)
            .map(|run| run.join("chain/.watch-incident.lock"))
            .map_err(|error| error.to_string())
    }
}

/// Publish only after the Store transaction has finished and the caller has verified its result.
pub(in super::super) fn publish(publication: Publication) -> Result<(), String> {
    let writer = &publication.landing.common.writer_run_id;
    let mut record = match ChainRecord::<Outcome>::read(&publication.state, writer) {
        Ok(prior)
            if prior.common.batch_id == publication.landing.common.batch_id
                && prior.common.repository == publication.landing.common.repository
                && prior.common.items == publication.landing.common.items =>
        {
            prior
        }
        Ok(_) => return Err("previous outcome belongs to another landing".into()),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let mut common = publication.landing.common;
            common.attempt = 0;
            ChainRecord {
                common,
                step: Outcome {
                    entries: Vec::new(),
                },
            }
        }
        Err(_) => return Err("previous outcome is unreadable".into()),
    };
    if let Some(prior) = record
        .step
        .entries
        .iter_mut()
        .find(|entry| entry.key == publication.entry.key)
    {
        if prior == &publication.entry || prior.state == "done" {
            return Ok(());
        }
        *prior = publication.entry;
    } else {
        record.step.entries.push(publication.entry);
    }
    record.common.attempt = record
        .common
        .attempt
        .checked_add(1)
        .ok_or("outcome attempt overflow")?;
    record.common.time = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    record.common.state = if record
        .step
        .entries
        .iter()
        .all(|entry| entry.state == "done")
        && record.step.entries.len() == record.common.items.len()
    {
        "done"
    } else {
        "proof missing"
    }
    .into();
    record.common.reason =
        (record.common.state != "done").then(|| "One or more items still need proof.".into());
    record
        .write(&publication.state)
        .map(|_| ())
        .map_err(|error| error.to_string())
}
