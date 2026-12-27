use super::Prepared;
use crate::close_proof::{points, Check, PointKind, Refusal};
use chrono::Utc;
use pg_worker_core::{
    redact::redact,
    run::chain_record::{self, LandingQueue, Outcome, OutcomeEntry, Proof, Receipt, Writer},
};
use std::{collections::BTreeMap, path::PathBuf};

pub(in super::super) struct Publication {
    state: PathBuf,
    landing: Receipt<LandingQueue>,
    entry: OutcomeEntry,
    pub failed: bool,
}

impl Publication {
    pub fn from_prepared(p: &Prepared, refusal: Option<&Refusal>) -> Option<Self> {
        let landing = p.landing.clone()?;
        let key = p.row["key"].as_str()?;
        let merge = landing.detail.landing.merge_commit.as_deref()?;
        let mut proofs = BTreeMap::new();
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
                        format!("vote.json {}", landing.detail.landing.reviewed_head),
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
                                            entry.install.watch_end_ms().unwrap_or_default()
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
                proofs.insert(redact(point.words), Proof { line, reference });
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
        chain_record::watch_incident_lock(&self.state, &self.landing.common.writer_run_id)
            .map_err(|error| error.to_string())
    }
}

/// Publish only after the Store transaction has finished and the caller has verified its result.
pub(in super::super) fn publish(publication: Publication) -> Result<(), String> {
    let writer = Writer::lock(
        &publication.state,
        &publication.landing.common.writer_run_id,
    )
    .map_err(|error| error.to_string())?;
    let mut record = match writer.read::<Outcome>() {
        Ok(Some(prior)) if chain_record::same_batch(&prior.common, &publication.landing.common) => {
            prior
        }
        Ok(Some(_)) => return Err("previous outcome belongs to another landing".into()),
        Ok(None) => {
            let mut common = publication.landing.common.clone();
            common.attempt = 0;
            Receipt {
                common,
                detail: Outcome {
                    missing_goals: Vec::new(),
                    proofs: BTreeMap::new(),
                    entries: Vec::new(),
                },
            }
        }
        Err(_) => return Err("previous outcome is unreadable".into()),
    };
    if let Some(prior) = record
        .detail
        .entries
        .iter_mut()
        .find(|entry| entry.key == publication.entry.key)
    {
        if prior == &publication.entry || prior.state == "done" {
            return Ok(());
        }
        *prior = publication.entry;
    } else {
        record.detail.entries.push(publication.entry);
    }
    record.common.attempt = record
        .common
        .attempt
        .checked_add(1)
        .ok_or("outcome attempt overflow")?;
    record.common.time = Utc::now();
    record.common.state = if record
        .detail
        .entries
        .iter()
        .all(|entry| entry.state == "done")
        && record.detail.entries.len() == record.common.items.len()
    {
        "done"
    } else {
        "proof missing"
    }
    .into();
    record.common.reason =
        (record.common.state != "done").then(|| "One or more items still need proof.".into());
    writer.write(&record).map_err(|error| error.to_string())
}
