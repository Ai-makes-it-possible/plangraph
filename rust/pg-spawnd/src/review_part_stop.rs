//! Stop a review from repeating a provider answer that cannot change within one run.
use super::Attempt;
use crate::placement::Args;
use pg_worker_core::{
    outcome::markers::{permanent, Permanent},
    review_run::fallback_legs,
    review_split::digest,
    run::{record::RunRecord, record_io::atomic_write_private},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

/// Parts in a row with one permanent reason after which the review stops.
const SAME_REASON_PARTS: usize = 3;

/// The permanent answer one seat received, naming the leg and model that were asked.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Answer {
    part: usize,
    leg: String,
    model: String,
    reason: String,
    answer: String,
    run_id: String,
}

impl Answer {
    /// The provider's permanent answer to the seat on `leg`, when its output holds one.
    fn read(
        part: usize,
        run_id: &str,
        leg: &Value,
        stdout: &str,
        stderr: &str,
    ) -> Option<(Permanent, Self)> {
        let (kind, answer) = permanent(stdout, stderr)?;
        let reason = match kind {
            Permanent::ModelGone => "model_gone",
            Permanent::Unauthorized => "unauthorized",
        };
        let answer = Self {
            part,
            leg: leg["id"].as_str().unwrap_or_default().into(),
            model: leg["model"].as_str().unwrap_or_default().into(),
            reason: reason.into(),
            answer,
            run_id: run_id.into(),
        };
        Some((kind, answer))
    }

    /// The reason a review ends with when no other answer can follow this one.
    pub(super) fn describe(&self) -> String {
        format!("{}: {} answered: {}", self.reason, self.model, self.answer)
    }
}

/// The legs refused for one writer run, or for one seat group without a writer.
pub(super) struct Refused {
    directory: PathBuf,
    answers: Vec<Answer>,
}

impl Refused {
    /// Read the refusals earlier review groups of the same run stored.
    pub(super) fn load(state: &Path, run: &str) -> Self {
        let directory = state
            .join("review-refused")
            .join(&digest(run.as_bytes())[..32]);
        let answers = std::fs::read_dir(&directory)
            .into_iter()
            .flatten()
            .filter_map(|entry| std::fs::read(entry.ok()?.path()).ok())
            .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
            .collect();
        Self { directory, answers }
    }

    pub(super) fn legs(&self) -> BTreeSet<String> {
        self.answers.iter().map(|one| one.leg.clone()).collect()
    }

    pub(super) fn answers(&self) -> &[Answer] {
        &self.answers
    }

    /// Refuse the leg. One file per leg lets the families of one run write without a lock.
    fn add(&mut self, answer: &Answer) {
        if self.answers.iter().any(|one| one.leg == answer.leg) {
            return;
        }
        let path = self
            .directory
            .join(format!("{}.json", &digest(answer.leg.as_bytes())[..32]));
        let bytes = serde_json::to_vec(answer).expect("refusal serializes");
        if std::fs::create_dir_all(&self.directory).is_err()
            || atomic_write_private(&path, &bytes).is_err()
        {
            eprintln!("review leg {}: could not store its refusal", answer.leg);
        }
        self.answers.push(answer.clone());
    }
}

/// Read each finished seat once: refuse a gone leg and extend or end the streak of equal answers.
/// Returns whether any seat was read, so the caller persists the change.
pub(super) fn settle(
    state: &Path,
    attempts: &mut [Vec<Attempt>],
    streak: &mut Vec<Answer>,
    refused: &mut Refused,
) -> bool {
    let mut read = false;
    for (part, attempts) in attempts.iter_mut().enumerate() {
        for attempt in attempts.iter_mut().filter(|attempt| !attempt.settled) {
            let Ok(mut record) = crate::records::read_record(state, &Value::from(&*attempt.id))
            else {
                continue;
            };
            crate::result_owner::hydrate_join(state, &mut record);
            if !crate::runs::terminal(&record) {
                continue;
            }
            attempt.settled = true;
            read = true;
            let found = crate::review_split::seat_verdict(state, &record)
                .is_none()
                .then(|| {
                    let tail = |name: &str| record[name].as_str().unwrap_or_default();
                    let last = record["attempts"].as_array()?.last()?;
                    let stdout = last["stdout_tail"].as_str().unwrap_or(tail("stdout_tail"));
                    let stderr = last["stderr_tail"].as_str().unwrap_or(tail("stderr_tail"));
                    Answer::read(part, &attempt.id, &last["leg"], stdout, stderr)
                })
                .flatten();
            let Some((kind, answer)) = found else {
                streak.clear();
                continue;
            };
            if streak.last().is_some_and(|one| one.reason != answer.reason) {
                streak.clear();
            }
            if kind == Permanent::ModelGone {
                attempt.gone = true;
                refused.add(&answer);
            }
            streak.push(answer);
        }
    }
    read
}

/// Refuse the leg of a failed seat whose model the provider no longer serves, and name the model
/// and the answer in the seat's record. The refusal holds for the writer run that asked.
pub(crate) fn refuse_gone(
    state: &Path,
    writer: Option<&str>,
    record: &mut RunRecord,
    leg: &Value,
) -> bool {
    let tail = |name: &str| record.get(name).and_then(Value::as_str).unwrap_or_default();
    let run_id = tail("run_id");
    let Some((Permanent::ModelGone, answer)) =
        Answer::read(0, run_id, leg, tail("stdout_tail"), tail("stderr_tail"))
    else {
        return false;
    };
    if let Some(writer) = writer {
        Refused::load(state, writer).add(&answer);
    }
    record.set("reason", json!(answer.describe()));
    let mut refused = record.get("refused_legs").cloned().unwrap_or(json!([]));
    if let Some(rows) = refused.as_array_mut() {
        rows.push(json!(answer));
    }
    record.set("refused_legs", refused);
    true
}

/// The legs already refused for the writer run a request names.
pub(crate) fn refused_for(state: &Path, args: &Args) -> BTreeSet<String> {
    writer(args).map_or_else(BTreeSet::new, |run| Refused::load(state, run).legs())
}

/// The writer run whose review this request is.
pub(crate) fn writer(args: &Args) -> Option<&str> {
    args.get("card")?["native_writer_run"].as_str()
}

/// Leave legs refused for the writer run out of a new route, and say so in it. A pinned request
/// and a route with no other leg stay as they are: the leg answers again and says why.
pub(crate) fn skip_refused(state: &Path, args: &Args, plan: &mut Value) {
    if args.get("no_fallthrough") == Some(&json!(true))
        || args.get("leg").is_some_and(|leg| !leg.is_null())
    {
        return;
    }
    let Some(run) = writer(args) else { return };
    let refused = Refused::load(state, run);
    let Some(legs) = plan["legs"].as_array() else {
        return;
    };
    let answer = |leg: &Value| refused.answers.iter().find(|one| leg["id"] == *one.leg);
    let open: Vec<Value> = legs
        .iter()
        .filter(|leg| answer(leg).is_none())
        .cloned()
        .collect();
    let skipped: Vec<Value> = legs
        .iter()
        .filter_map(answer)
        .map(|one| crate::spawn::route_skip(&json!(one.leg), &one.describe(), json!(one.run_id)))
        .collect();
    let Some(next) = fallback_legs(&open).next().cloned() else {
        return;
    };
    if skipped.is_empty() {
        return;
    }
    if answer(&plan["first_leg"]).is_some() {
        plan["first_leg"] = next;
    }
    plan["legs"] = json!(open);
    if !plan["skipped"].is_array() {
        plan["skipped"] = json!([]);
    }
    if let Some(rows) = plan["skipped"].as_array_mut() {
        rows.extend(skipped);
    }
}

/// The answer that ends the review: the same reason on enough different parts in a row.
pub(super) fn stopped(streak: &[Answer]) -> Option<&Answer> {
    let parts: BTreeSet<_> = streak.iter().map(|one| one.part).collect();
    (parts.len() >= SAME_REASON_PARTS)
        .then(|| streak.last())
        .flatten()
}

/// Why the writer run that asked for this review no longer needs a verdict.
pub(super) fn writer_ended(state: &Path, run: Option<&str>) -> Option<&'static str> {
    let directory = pg_worker_core::run::record::run_dir(state, run?).ok()?;
    let record = crate::records::read_record_file(&directory.join("record.json")).ok()?;
    if record["status"] == "cancelled" || directory.join("cancelled").exists() {
        return Some("review_writer_cancelled");
    }
    (crate::runs::terminal(&record) && !record["pushed"].is_null())
        .then_some("review_writer_published")
}
