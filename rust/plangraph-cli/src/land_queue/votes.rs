//! The review records of this computer and what they say about one head.
use super::judge::{sentences, Votes};
#[cfg(test)]
pub(super) use pg_worker_core::review_text::names_high;
use pg_worker_core::{
    landing_vote::{self, StoredReview},
    review_split::SeatVerdict,
    run::{chain_record, record, record_file, review_signal},
    writer_families::resolve_families,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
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
    refusal: Option<String>,
}

/// Every review seat per head, and the heads a damaged record names.
#[derive(Default)]
pub(super) struct Records {
    pub(crate) reviews: BTreeMap<String, Vec<Review>>,
    pub(crate) damaged: BTreeSet<String>,
}

impl Records {
    pub(super) fn check_readable(&self, head: &str) -> Result<(), String> {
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
        let refusals: BTreeSet<_> = reviews
            .iter()
            .filter(|seat| outside(&seat.family, writers, canonical))
            .filter_map(|seat| seat.refusal.as_deref())
            .collect();
        if !refusals.is_empty() {
            return Err(refusals.into_iter().collect::<Vec<_>>().join(", "));
        }
        Ok(count(&reviews, approval, writers, canonical))
    }
}

/// The seat of a record. `None` for another role, an unfinished run, a shadow review, a copy of
/// another host's run and a run without a witnessed family: the declared leg never stands in.
fn review(record: &Value, run: &str) -> Option<Review> {
    let head = record["head_sha"].as_str()?;
    let family = landing_vote::completed_family(record, head)?;
    let batch = chain_record::is_batch_seat(record);
    let mut seat = Review {
        family: family.to_owned(),
        batch_run: None,
        part: record["review_group"].is_object(),
        passed: false,
        decided: false,
        high: false,
        answer: String::new(),
        refusal: None,
    };
    match landing_vote::stored_review(record, head, family) {
        StoredReview::Counts { answer, verdict }
            if !batch && landing_vote::valid_answer(&answer, head) =>
        {
            seat.passed = verdict == SeatVerdict::Pass;
            seat.decided = seat.passed
                || verdict == SeatVerdict::RequestChanges && landing_vote::has_findings(&answer);
            seat.answer = answer;
        }
        StoredReview::Blocks { answer, high } => {
            seat.high = high;
            if !high || answer.is_none() {
                let reason = if high {
                    "stored answers contain a HIGH"
                } else {
                    "refused this head"
                };
                seat.refusal = Some(format!("completed review {run}: {reason}"));
            }
        }
        _ => return None,
    }
    Some(seat)
}

/// Reuse the Keeper's protected remote-record mirror when the seat ran on another host.
pub(super) fn configured_mirror(config: &Path) -> Option<PathBuf> {
    let file = record_file::open_owned(config, &[], "keeper.json", false, true).ok()?;
    let contents: Value = serde_json::from_slice(&record_file::read_opened(file).ok()?).ok()?;
    fs::canonicalize(contents["spawner_records_dir"].as_str()?).ok()
}

/// Open only the named host and run beneath the protected mirror.
fn mirrored_seat(root: &Path, seat: &chain_record::Seat) -> Option<Value> {
    let file = record_file::open_owned(
        root,
        &[&seat.computer, &seat.run_id],
        "record.json",
        false,
        false,
    )
    .ok()?;
    serde_json::from_slice(&record_file::read_opened(file).ok()?).ok()
}

/// Read every run record once. A missing or unlistable run folder is an unreadable source.
pub(super) fn read(
    state: &Path,
    mirror: Option<&Path>,
    repository: &str,
    python: &dyn Fn() -> Command,
) -> Result<Records, String> {
    let root = state.join("runs");
    let runs = fs::read_dir(root).map_err(|error| format!("run records: {}", error.kind()))?;
    let mut records = Records::default();
    let mut batch_votes = Vec::new();
    let mut batch_seats = HashMap::new();
    for run in runs {
        let run = run.map_err(|error| format!("run records: {}", error.kind()))?;
        if run.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let path = run.path().join("record.json");
        let bytes = match record_file::read_bytes(&path) {
            Ok(bytes) => bytes,
            Err(record_file::ReadError::Missing) => continue,
            Err(record_file::ReadError::Invalid) => {
                return Err(format!(
                    "run record {} is unreadable",
                    run.file_name().to_string_lossy()
                ))
            }
        };
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(record) if record.is_object() => {
                let head = record["head_sha"].as_str().unwrap_or_default();
                if let Some(seat) = review(&record, &run.file_name().to_string_lossy()) {
                    records
                        .reviews
                        .entry(head.to_owned())
                        .or_default()
                        .push(seat);
                }
                if chain_record::is_batch_seat(&record) {
                    if let Some(id) = record["run_id"].as_str().filter(|id| {
                        !review_signal::is_origin_copy(&record)
                            && record::valid_run_id(id)
                            && run.file_name() == *id
                    }) {
                        batch_seats.insert(id.to_owned(), record);
                    }
                    continue;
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
            _ => records
                .damaged
                .extend(crate::pull_requests::record_head(&bytes)),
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
        for seat in &row.detail.seats {
            if batch_seats.contains_key(&seat.run_id) {
                continue;
            }
            if let Some(mirrored) = mirror
                .and_then(|root| mirrored_seat(root, seat))
                .filter(|record| record["run_id"] == seat.run_id && record["host"] == seat.computer)
            {
                if mirrored["head_sha"] == row.detail.head {
                    if let Some(dissent) = review(&mirrored, &seat.run_id)
                        .filter(|review| review.high || review.refusal.is_some())
                    {
                        records
                            .reviews
                            .entry(row.detail.head.clone())
                            .or_default()
                            .push(dissent);
                    }
                }
                batch_seats.insert(seat.run_id.clone(), mirrored);
            }
        }
        if row.common.state != "accepted" {
            continue;
        }
        let checked = row
            .detail
            .seats
            .iter()
            .map(|seat| {
                let witness = row.detail.counting_witness(seat, true)?;
                landing_vote::accepted_seat_answer(
                    batch_seats.get(&seat.run_id)?,
                    &row.common.writer_run_id,
                    seat,
                    witness,
                )?;
                (families.get(&seat.served_model).and_then(Option::as_deref)
                    == Some(seat.served_family.as_str()))
                .then(|| Review {
                    family: seat.served_family.clone(),
                    batch_run: Some(row.common.writer_run_id.clone()),
                    part: false,
                    passed: true,
                    decided: true,
                    high: false,
                    answer: seat.guarded_paths.clone(),
                    refusal: None,
                })
            })
            .collect::<Option<Vec<_>>>();
        if let Some(checked) = checked {
            records
                .reviews
                .entry(row.detail.head)
                .or_default()
                .extend(checked);
        }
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
    let outside = |family: &str| outside(family, writers, canonical);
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

/// Compare the reviewer to the writers using the Keeper's canonical family names.
fn outside(family: &str, writers: &BTreeSet<String>, canonical: &HashMap<String, String>) -> bool {
    !writers.contains(canonical.get(family).map_or(family, String::as_str))
}

#[cfg(test)]
#[path = "vote_receipt_tests.rs"]
mod vote_receipt_tests;
