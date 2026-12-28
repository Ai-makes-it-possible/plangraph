//! The review records of this computer and what they say about one head.
use super::judge::{sentences, Votes};
#[cfg(test)]
pub(super) use pg_worker_core::review_text::names_high;
use pg_worker_core::{
    landing_vote, review_split::SeatVerdict, review_text, run::chain_record,
    writer_families::resolve_families,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs, io,
    path::Path,
    process::Command,
};

/// One completed review seat.
#[derive(Clone, Debug)]
pub(crate) struct Review {
    pub family: String,
    batch_run: Option<String>,
    /// One part of a split review: it can refuse, but only the stored approval of the whole counts.
    part: bool,
    /// The answer is a PASS verdict.
    passed: bool,
    /// The answer is a PASS verdict, or a REQUEST_CHANGES verdict that names its findings: one
    /// without a readable finding may hold a HIGH nobody sees.
    decided: bool,
    high: bool,
    answer: String,
}

/// Every review seat per head, and the heads a damaged record names.
#[derive(Default)]
pub(super) struct Records {
    pub(crate) reviews: BTreeMap<String, Vec<Review>>,
    pub(crate) damaged: BTreeSet<String>,
    review_refusals: BTreeMap<String, BTreeSet<String>>,
}

impl Records {
    pub(super) fn check_readable(&self, head: &str) -> Result<(), String> {
        if let Some(reasons) = self.review_refusals.get(head) {
            return Err(reasons.iter().cloned().collect::<Vec<_>>().join(", "));
        }
        if self.damaged.contains(head) {
            return Err("a damaged run record names this head".into());
        }
        Ok(())
    }

    /// Whether the batch vote on this head still needs its exact PR handover.
    pub(super) fn missing_handover(&self, head: &str, handed_run: Option<&str>) -> bool {
        let mut runs = self
            .reviews
            .get(head)
            .into_iter()
            .flatten()
            .filter_map(|seat| seat.batch_run.as_deref())
            .peekable();
        runs.peek().is_some() && !runs.any(|run| Some(run) == handed_run)
    }

    /// Evaluate the exact head's review records and any joined split approval.
    pub(super) fn for_head(
        &self,
        head: &str,
        handed_run: Option<&str>,
        approval: &BTreeSet<String>,
        writers: &BTreeSet<String>,
        canonical: &HashMap<String, String>,
    ) -> Result<Votes, String> {
        self.check_readable(head)?;
        let reviews: Vec<_> = self
            .reviews
            .get(head)
            .into_iter()
            .flatten()
            .filter(|seat| {
                seat.high || seat.batch_run.is_none() || seat.batch_run.as_deref() == handed_run
            })
            .cloned()
            .collect();
        Ok(count(&reviews, approval, writers, canonical))
    }
}

/// The seat of a record. `None` for another role, an unfinished run, a shadow review, a copy of
/// another host's run and a run without a witnessed family: the declared leg never stands in.
fn review(record: &Value) -> Result<Option<Review>, &'static str> {
    let Some((head, family)) = record["head_sha"]
        .as_str()
        .and_then(|head| landing_vote::completed_family(record, head).map(|family| (head, family)))
    else {
        return Ok(None);
    };
    let (answer, high) = landing_vote::completed_answer(record, head, family)?;
    let verdict = landing_vote::valid_answer(&answer, head)
        .then(|| review_text::completed_seat_verdict(record, &answer))
        .flatten()
        .map(|d| d.verdict());
    let has_findings = high || landing_vote::has_findings(&answer);
    let batch = chain_record::is_batch_seat(record);
    if batch && !high {
        return Ok(None);
    }
    let passed = !batch && verdict == Some(SeatVerdict::Pass);
    Ok(Some(Review {
        family: family.to_owned(),
        batch_run: None,
        part: record["review_group"].is_object(),
        passed,
        decided: passed || !batch && verdict == Some(SeatVerdict::RequestChanges) && has_findings,
        high,
        answer,
    }))
}

/// Read every run record once. A missing or unlistable run folder is an unreadable source.
pub(super) fn read(
    state: &Path,
    repository: &str,
    python: &dyn Fn() -> Command,
) -> Result<Records, String> {
    let root = state.join("runs");
    let runs = fs::read_dir(root).map_err(|error| format!("run records: {}", error.kind()))?;
    let mut records = Records::default();
    let mut batch_votes = Vec::new();
    for run in runs {
        let run = run.map_err(|error| format!("run records: {}", error.kind()))?;
        let path = run.path().join("record.json");
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                continue
            }
            Err(error) => {
                return Err(format!(
                    "run record {} is unreadable: {}",
                    run.file_name().to_string_lossy(),
                    error.kind()
                ));
            }
        };
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(record) if record.is_object() => {
                let head = record["head_sha"].as_str().unwrap_or_default();
                match review(&record) {
                    Ok(Some(seat)) => records
                        .reviews
                        .entry(head.to_owned())
                        .or_default()
                        .push(seat),
                    Err(reason) => {
                        records
                            .review_refusals
                            .entry(head.to_owned())
                            .or_default()
                            .insert(format!(
                                "completed review {}: {reason}",
                                run.file_name().to_string_lossy()
                            ));
                    }
                    Ok(None) => {}
                }
                let writer_head = record["final_head"]
                    .as_str()
                    .or(record["head_sha"].as_str());
                if let Some(id) = record["run_id"]
                    .as_str()
                    .filter(|id| record["role"] == "implement" && run.file_name() == *id)
                {
                    if matches!(chain_record::present(state, id), Ok(false)) {
                        continue;
                    }
                    match chain_record::review_vote(state, &record) {
                        Ok(Some(row)) if row.common.repository.eq_ignore_ascii_case(repository) => {
                            batch_votes.push(row);
                        }
                        Ok(_) => {}
                        Err(_) if writer_head.is_some() => {
                            records.damaged.extend(writer_head.map(str::to_owned));
                        }
                        Err(error) => return Err(format!("chain vote unreadable: {error}")),
                    }
                }
            }
            _ => {
                if let Some(head) = crate::pull_requests::record_head(&bytes) {
                    records
                        .review_refusals
                        .entry(head)
                        .or_default()
                        .insert(format!(
                            "run record {} is unreadable",
                            run.file_name().to_string_lossy()
                        ));
                }
            }
        }
    }
    let models = batch_votes
        .iter()
        .flat_map(|row| &row.detail.seats)
        .filter(|seat| !seat.served_model.is_empty())
        .map(|seat| seat.served_model.clone())
        .collect::<BTreeSet<_>>();
    let families = if models.is_empty() {
        HashMap::new()
    } else {
        resolve_families(&models, python)?
    };
    for row in batch_votes {
        let votes = records.reviews.entry(row.detail.head.clone()).or_default();
        votes.extend(row.detail.seats.iter().map(|seat| Review {
            family: seat.served_family.clone(),
            batch_run: Some(row.common.writer_run_id.clone()),
            part: false,
            passed: seat.verdict == "ACCEPT",
            decided: row.common.state == "accepted"
                && row.detail.counting_witness(seat, true).is_some()
                && families.get(&seat.served_model).and_then(Option::as_deref)
                    == Some(seat.served_family.as_str()),
            high: seat.high != 0,
            answer: seat.guarded_paths.clone(),
        }));
    }
    Ok(records)
}

/// The votes of the families outside `writers`. `approval` holds the families of the stored
/// approval of the whole head; `canonical` maps a family name to the keeper's name of it.
pub(crate) fn count(
    reviews: &[Review],
    approval: &BTreeSet<String>,
    writers: &BTreeSet<String>,
    canonical: &HashMap<String, String>,
) -> Votes {
    let outside = |family: &str| {
        let family = canonical.get(family).map_or(family, String::as_str);
        !writers.contains(family)
    };
    let approved = approval.iter().any(|family| outside(family));
    let clean = || {
        reviews
            .iter()
            .filter(|seat| outside(&seat.family) && !seat.high && seat.decided)
    };
    Votes {
        counting: approved || clean().any(|seat| !seat.part),
        high: reviews
            .iter()
            .any(|seat| outside(&seat.family) && seat.high),
        sentences: clean()
            .filter(|seat| !seat.part || approved && seat.passed)
            .flat_map(|seat| sentences(&seat.answer))
            .collect(),
    }
}

#[cfg(test)]
#[path = "vote_receipt_tests.rs"]
mod vote_receipt_tests;
