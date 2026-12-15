//! Prepare the train merge's second parent from an accepted batch's own commits.
use super::train::PartIn;
use super::{cut, git};
use pg_worker_core::run::record::valid_run_id;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// A linear batch range must begin at its pinned writer base.
pub(super) fn source_commits(repo: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    if !super::chain::full_sha(base)
        || !super::chain::full_sha(head)
        || !git::is_ancestor(repo, base, head)?
    {
        return Err(format!("invalid writer range {base}..{head}"));
    }
    let range = format!("{base}..{head}");
    if !git::out(repo, &["rev-list", "--merges", &range])?.is_empty() {
        return Err(format!("writer range {range} contains a merge"));
    }
    let commits = git::commits(repo, &range)?;
    if commits.is_empty() {
        return Err(format!("writer range {range} has no commits"));
    }
    Ok(commits)
}

/// The admitted range and owner of an exact accepted native writer head.
pub(super) struct NativeBatch {
    pub(super) base: String,
    pub(super) writer: Option<String>,
    seats: BTreeSet<String>,
    pub(super) checked_at: Option<i64>,
}

impl NativeBatch {
    /// Pin the READY part to the same writer, base and seat as the stored acceptance.
    fn bind(&self, part: &mut PartIn) -> bool {
        let Some(writer) = self.writer.as_deref() else {
            return false;
        };
        if part.check_receipt().is_err()
            || (self.checked_at.is_none() && !self.seats.contains(&part.receipt.run_id))
            || part
                .own_base
                .as_ref()
                .is_some_and(|base| base != &self.base)
            || part
                .receipt
                .writer_run_id
                .as_deref()
                .is_some_and(|id| id != writer)
        {
            return false;
        }
        part.own_base = Some(self.base.clone());
        part.receipt.writer_run_id = Some(writer.to_owned());
        if !self.seats.contains(&part.receipt.run_id) {
            part.receipt.run_id = writer.to_owned();
        }
        true
    }
}

/// Identify a selection that includes an eligible native replay range or writer receipt.
pub(super) fn is_native<'a>(
    batches: &BTreeMap<String, NativeBatch>,
    mut parts: impl Iterator<Item = &'a PartIn>,
) -> bool {
    parts.any(|part| {
        part.own_base.is_some()
            || part.receipt.writer_run_id.is_some()
            || batches.contains_key(&part.head)
    })
}

/// Attach a valid writer receipt to a READY part or explain why the tick skipped it.
pub(super) fn bind_part(batches: &BTreeMap<String, NativeBatch>, part: &mut PartIn) -> bool {
    if batches
        .get(&part.head)
        .is_some_and(|batch| batch.bind(part))
    {
        return true;
    }
    eprintln!(
        "tick: part #{} has no matching green writer receipt for {}",
        part.pr, part.head
    );
    false
}

/// Find pinned writer ranges and owners from exact accepted native run receipts.
pub(super) fn native_batches(
    home: &Path,
    repo: &Path,
) -> Result<BTreeMap<String, NativeBatch>, String> {
    let root = home.join(".local/state/plangraph/runs");
    let repo = repo.canonicalize().map_err(|error| error.to_string())?;
    let mut batches = BTreeMap::<String, NativeBatch>::new();
    let rows = match std::fs::read_dir(root) {
        Ok(rows) => rows,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(batches),
        Err(error) => return Err(error.to_string()),
    };
    for row in rows {
        let row = row.map_err(|error| error.to_string())?;
        let path = row.path().join("record.json");
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        let record: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        if record["run_kind"] != "native-codex" {
            continue;
        }
        let scope = record["repo"]
            .as_str()
            .and_then(|path| Path::new(path).canonicalize().ok());
        if scope.as_ref() != Some(&repo) {
            continue;
        }
        let Some(base) = record["admitted_base_sha"]
            .as_str()
            .filter(|sha| super::chain::full_sha(sha))
        else {
            continue;
        };
        let directory = row.file_name();
        let Some(writer) = record["run_id"]
            .as_str()
            .filter(|run| valid_run_id(run) && directory.to_str() == Some(run))
        else {
            continue;
        };
        let checked = &record["writer_checks_only"];
        if let Some((head, at)) = checked["head"]
            .as_str()
            .zip(checked["accepted_at"].as_f64())
        {
            if super::chain::full_sha(head)
                && at.is_finite()
                && at > 0.0
                && record["final_head"] == head
                && record["review_status"] == "deferred_to_batch_seat"
                && record["review_causes"]
                    .as_array()
                    .is_some_and(|causes| !causes.is_empty())
                && record["fast_checks"]["head"] == head
                && record["fast_checks"]["status"] == "passed"
            {
                merge_batch(
                    &mut batches,
                    head,
                    base,
                    writer,
                    BTreeSet::new(),
                    Some(at as i64),
                )?;
            }
        }
        for review in record["reviews"].as_array().into_iter().flatten() {
            let acceptance = &review["head_acceptance"];
            let Some(head) = acceptance["head"]
                .as_str()
                .filter(|sha| super::chain::full_sha(sha))
            else {
                continue;
            };
            if review["verdict"] != "ACCEPT"
                || review["head"] != head
                || acceptance["fast_checks"]["head"] != head
                || acceptance["fast_checks"]["status"] != "passed"
            {
                continue;
            }
            let Some(seats) = acceptance["seat_runs"]
                .as_array()
                .and_then(|seats| {
                    seats
                        .iter()
                        .map(|seat| {
                            seat.as_str()
                                .filter(|id| valid_run_id(id))
                                .map(str::to_owned)
                        })
                        .collect::<Option<BTreeSet<_>>>()
                })
                .filter(|seats| !seats.is_empty())
            else {
                continue;
            };
            merge_batch(&mut batches, head, base, writer, seats, None)?;
        }
    }
    Ok(batches)
}

/// Combine receipts for one writer and refuse an exact head claimed by several writers.
fn merge_batch(
    batches: &mut BTreeMap<String, NativeBatch>,
    head: &str,
    base: &str,
    writer: &str,
    seats: BTreeSet<String>,
    checked_at: Option<i64>,
) -> Result<(), String> {
    if let Some(previous) = batches.get_mut(head) {
        if previous.base != base {
            return Err(format!(
                "conflicting writer ranges for accepted head {head}"
            ));
        }
        if previous.writer.as_deref() == Some(writer) {
            previous.seats.extend(seats);
            previous.checked_at = previous.checked_at.max(checked_at);
        } else {
            previous.writer = None;
        }
    } else {
        batches.insert(
            head.into(),
            NativeBatch {
                base: base.into(),
                writer: Some(writer.to_owned()),
                seats,
                checked_at,
            },
        );
    }
    Ok(())
}

/// Replay onto the current prefix, then restore the scratch checkout to that prefix.
/// Returning no merge parent means that the accepted batch cannot yet apply.
pub(super) fn prepare(
    checkout: &Path,
    prefix: &str,
    commits: &[String],
    date: &str,
) -> Result<Option<String>, String> {
    let replayed = commits
        .iter()
        .try_for_each(|commit| cut::pick_at(checkout, commit, Some(date)));
    let parent = match replayed {
        Ok(()) => Some(git::out(checkout, &["rev-parse", "HEAD"])?),
        Err(error) => {
            if git::out(checkout, &["rev-parse", "--verify", "CHERRY_PICK_HEAD"]).is_err() {
                return Err(error);
            }
            git::out(checkout, &["cherry-pick", "--abort"])?;
            None
        }
    };
    git::out(checkout, &["checkout", "-q", "--detach", prefix])?;
    Ok(parent)
}
