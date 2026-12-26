//! Stop a review from repeating a provider answer that cannot change within one run.
use super::{inspect, state_file::Saved};
use crate::{
    errors::ToolError,
    placement::{parameter, Args},
};
use pg_worker_core::{
    outcome::markers::{permanent, Permanent},
    review_run::fallback_legs,
    review_split::digest,
    run::{record::RunRecord, record_io::atomic_write_private},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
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
    /// Read the refusals stored for this run. Each admission and each launch reads them again,
    /// since another review of the same run may have added one since.
    pub(super) fn load(state: &Path, run: &str) -> Self {
        let directory = state
            .join("review-refused")
            .join(&digest(run.as_bytes())[..32]);
        let mut answers: Vec<Answer> = std::fs::read_dir(&directory)
            .into_iter()
            .flatten()
            .filter_map(|entry| std::fs::read(entry.ok()?.path()).ok())
            .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
            .collect();
        answers.sort_by(|left, right| left.leg.cmp(&right.leg));
        Self { directory, answers }
    }

    pub(super) fn legs(&self) -> BTreeSet<String> {
        self.answers.iter().map(|one| one.leg.clone()).collect()
    }

    pub(super) fn answers(&self) -> &[Answer] {
        &self.answers
    }

    /// The refusal that names why `stuck` seats have no leg left: the one such a seat received,
    /// else the refusal of a leg in their route. A leg outside the route explains nothing.
    pub(super) fn explaining(&self, stuck: &[&str], route: &Value) -> Option<&Answer> {
        let routed = |one: &&Answer| fallback_route(route).any(|leg| leg["id"] == one.leg.as_str());
        self.answers
            .iter()
            .find(|one| stuck.contains(&one.run_id.as_str()))
            .or_else(|| self.answers.iter().find(routed))
    }

    /// Refuse the leg. One file per leg lets the families of one run write without a lock.
    fn add(&mut self, answer: &Answer) -> std::io::Result<()> {
        if self.answers.iter().any(|one| one.leg == answer.leg) {
            return Ok(());
        }
        let path = self
            .directory
            .join(format!("{}.json", &digest(answer.leg.as_bytes())[..32]));
        let bytes = serde_json::to_vec(answer).expect("refusal serializes");
        std::fs::create_dir_all(&self.directory)?;
        atomic_write_private(&path, &bytes)?;
        self.answers.push(answer.clone());
        Ok(())
    }
}

fn fallback_route(route: &Value) -> impl Iterator<Item = &Value> {
    route["legs"].as_array().into_iter().flatten()
}

/// The early end of one split review: the single result that both family slots, a spare seat and
/// a resumed call read. After it no part starts, no spare starts and no verdict passes.
pub(crate) struct Stopped {
    state: PathBuf,
    writer: Option<String>,
    path: PathBuf,
}

impl Stopped {
    /// A review is named by what was asked, not by the leg that answers it.
    pub(crate) fn of(state: &Path, args: &Args, manifest_digest: &str) -> Self {
        let review = digest(
            &serde_json::to_vec(&json!([
                "review-stop-v1",
                manifest_digest,
                args.get("card"),
                args.get("prompt"),
                args.get("review_of")
            ]))
            .expect("review identity serializes"),
        );
        Self {
            state: state.into(),
            writer: writer(args).map(str::to_owned),
            path: state.join("review-parts").join(format!("{review}.stopped")),
        }
    }

    /// Why the review ended. The writer run is asked again on each call.
    pub(crate) fn reason(&self) -> Option<String> {
        if let Some(ended) = writer_ended(&self.state, self.writer.as_deref()) {
            return Some(ended.into());
        }
        match std::fs::read_to_string(&self.path) {
            Ok(reason) => Some(reason),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => Some("review_stop_unreadable".into()),
        }
    }

    fn store(&self, reason: &str) -> std::io::Result<()> {
        if self.path.try_exists()? {
            return Ok(());
        }
        atomic_write_private(&self.path, reason.as_bytes())
    }
}

/// Read each finished seat once, part by part. Each answer refuses a gone leg, sets its part's
/// place in the row of permanent answers and may stop the review, before the next one is read.
/// Returns whether any seat was read, so the caller persists the change.
pub(super) fn settle(
    state: &Path,
    owner: &str,
    saved: &mut Saved,
    stopped: &Stopped,
) -> Result<bool, ToolError> {
    let mut refused = Refused::load(state, owner);
    let mut read = false;
    let Saved { attempts, answers } = saved;
    for (part, attempts) in attempts.iter_mut().enumerate() {
        // A part with a verdict breaks the row, whatever its other seats answered.
        let passed = inspect(state, attempts).0.is_some();
        if passed {
            answers.remove(&part);
        }
        for attempt in attempts.iter_mut().filter(|attempt| !attempt.settled) {
            let Ok(mut record) = crate::records::read_record(state, &Value::from(&*attempt.id))
            else {
                continue;
            };
            crate::result_owner::hydrate_join(state, &mut record);
            if !crate::runs::terminal(&record) {
                continue;
            }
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
            if let Some((Permanent::ModelGone, answer)) = &found {
                refused.add(answer).map_err(|_| {
                    parameter(format!(
                        "review leg {}: could not store its refusal",
                        answer.leg
                    ))
                })?;
                attempt.gone = true;
            }
            attempt.settled = true;
            read = true;
            match found {
                Some((_, answer)) if !passed => {
                    let reason = answer.describe();
                    answers.insert(part, answer);
                    if in_a_row(answers, part) {
                        stopped
                            .store(&reason)
                            .map_err(|_| parameter("could not store the review stop"))?;
                    }
                }
                _ => {
                    answers.remove(&part);
                }
            }
        }
    }
    Ok(read)
}

/// Whether `part` and the parts next to it received one reason often enough to stop.
fn in_a_row(answers: &BTreeMap<usize, Answer>, part: usize) -> bool {
    let reason = &answers[&part].reason;
    let same = |index: &usize| answers.get(index).is_some_and(|one| one.reason == *reason);
    let before = (0..part).rev().take_while(same).count();
    let after = (part + 1..).take_while(same).count();
    before + 1 + after >= SAME_REASON_PARTS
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
    let stored = writer.map_or(Ok(()), |writer| Refused::load(state, writer).add(&answer));
    // A surviving child process stays the seat's reason.
    if record.get("survivors").is_none() {
        let reason = match stored {
            Ok(()) => answer.describe(),
            Err(error) => format!("{}; refusal not stored: {error}", answer.describe()),
        };
        record.set("reason", json!(reason));
    }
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

/// The legs of `legs` that no refusal of the writer run names, and the route's note for each
/// other one. The refusals are read on every call. A pinned request and a list without another
/// leg stay whole: the leg answers again and says why.
pub(crate) fn open_legs(state: &Path, args: &Args, legs: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let whole = || (legs.to_vec(), Vec::new());
    if args.get("no_fallthrough") == Some(&json!(true))
        || args.get("leg").is_some_and(|leg| !leg.is_null())
    {
        return whole();
    }
    let Some(run) = writer(args) else {
        return whole();
    };
    let refused = Refused::load(state, run);
    let answer = |leg: &Value| refused.answers.iter().find(|one| leg["id"] == *one.leg);
    let open: Vec<Value> = legs
        .iter()
        .filter(|leg| answer(leg).is_none())
        .cloned()
        .collect();
    if fallback_legs(&open).next().is_none() {
        return whole();
    }
    let skipped = legs
        .iter()
        .filter_map(answer)
        .map(|one| crate::spawn::route_skip(&json!(one.leg), &one.describe(), json!(one.run_id)))
        .collect();
    (open, skipped)
}

/// Leave legs refused for the writer run out of a new route, and say so in it.
pub(crate) fn skip_refused(state: &Path, args: &Args, plan: &mut Value) {
    let Some(legs) = plan["legs"].as_array() else {
        return;
    };
    let (open, skipped) = open_legs(state, args, legs);
    if skipped.is_empty() {
        return;
    }
    if !open.iter().any(|leg| leg["id"] == plan["first_leg"]["id"]) {
        let Some(next) = fallback_legs(&open).next().cloned() else {
            return;
        };
        need_two_seats_unless_smart(plan, &next);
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

/// A route tagged for one smart seat keeps the tag only while a smart leg leads it. A weak leg
/// that moves up reviews as one of two.
fn need_two_seats_unless_smart(plan: &mut Value, next: &Value) {
    let smart = plan["smart_review_candidates"]
        .as_array()
        .is_some_and(|rows| {
            rows.iter()
                .any(|row| *row == next["id"] || row["id"] == next["id"])
        });
    if smart {
        return;
    }
    for tag in plan["reasons"].as_array_mut().into_iter().flatten() {
        if *tag == "smart_review_seat" || *tag == "smart_review_muse_seat" {
            *tag = json!("smart_review_weak_pair");
        }
    }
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
