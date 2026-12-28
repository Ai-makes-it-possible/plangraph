//! Read a cited exact-head chain vote for the Keeper's spawner evidence adapter.
use pg_worker_core::landing_vote::{self, StoredReview};
use pg_worker_core::run::{chain_record, record, record_file};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
};

#[path = "review_vote_witness.rs"]
mod witness;

#[cfg(all(test, unix))]
#[path = "review_vote_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "review_vote_binding_tests.rs"]
mod binding_tests;

#[derive(Deserialize)]
pub(crate) struct Request {
    runs_dir: Option<PathBuf>,
    // Older direct callers name the standard spawner state directory.
    state: Option<PathBuf>,
    runs: Vec<String>,
    key: String,
    head: Value,
    #[serde(default)]
    allow_cli_reported: bool,
    #[serde(default)]
    seat_only: bool,
    // Keeper has already opened these candidates under its record trust checks.
    records: Option<Vec<(String, Value)>>,
    #[serde(default)]
    expected_binding: Value,
    #[serde(default)]
    train_delta: Option<(String, Vec<String>)>,
    #[serde(default)]
    required_seat_legs: BTreeSet<String>,
}

impl Request {
    /// Give legacy runs to the existing reader and name any chain refusal.
    pub(crate) fn read(self) -> io::Result<Value> {
        self.read_seats().map_err(|error| {
            io::Error::other(format!(
                "review requires a readable accepted chain vote: {error}"
            ))
        })
    }

    /// Verify the writer binding before converting the receipt into Keeper seat evidence.
    fn read_seats(self) -> io::Result<Value> {
        let candidates = self.records.as_deref();
        if candidates.is_some_and(|rows| rows.len() > 1) {
            return Err(io::Error::other("ambiguous batch review citation"));
        }
        let batch = candidates
            .into_iter()
            .flatten()
            .any(|(_, row)| chain_record::is_batch_seat(row));
        let legacy_runs = self.state.as_ref().map(|state| state.join("runs"));
        let Some(runs_dir) = self.runs_dir.as_deref().or(legacy_runs.as_deref()) else {
            return if batch {
                Err(io::Error::other(
                    "writer state is unavailable to this adapter",
                ))
            } else {
                Ok(Value::Null)
            };
        };
        let (mut seats, mut seen) = (Vec::new(), BTreeSet::new());
        let mut abstained = false;
        for id in &self.runs {
            let local_chain = chain_record::present_in_runs(runs_dir, id)?;
            let cited = match (local_chain, candidates) {
                (true, _) | (_, None) => read_record(runs_dir, id)?,
                (false, Some([(_, candidate)])) => candidate.clone(),
                (false, Some(_)) => continue,
            };
            let batch_seat = chain_record::is_batch_seat(&cited);
            let Some(parent) = cited["native_writer_run"]
                .as_str()
                .filter(|_| cited["role"] == "review" && cited["origin_receipt"] != true)
            else {
                if batch_seat || (local_chain && cited["role"] == "review") {
                    return Err(io::Error::other("cited batch seat has no writer run"));
                }
                continue;
            };
            let parent_chain =
                record::valid_run_id(parent) && chain_record::present_in_runs(runs_dir, parent)?;
            if !local_chain && !parent_chain && !batch_seat {
                continue;
            }
            if !local_chain && candidates.is_some_and(|rows| self.bound_writer(id, rows).is_none())
            {
                return Err(io::Error::other("record identity mismatch"));
            }
            let writer = read_record(runs_dir, parent)?;
            if writer["run_id"] != parent {
                return Err(io::Error::other("writer run id mismatch"));
            }
            let row = chain_record::trusted_review_vote(runs_dir, &writer)?;
            let chosen = row
                .as_ref()
                .is_some_and(|row| row.detail.seats.iter().any(|seat| seat.run_id == *id));
            if !chosen && cited["run_id"] == *id && self.names_item(&cited) {
                if let Some(head) = cited["head_sha"]
                    .as_str()
                    .filter(|head| self.names_head(head))
                {
                    if let Some(family) = landing_vote::completed_family(&cited, head) {
                        if landing_vote::stored_review(&cited, head, family)
                            == StoredReview::NoEvidence
                        {
                            abstained = true;
                            continue;
                        }
                    }
                }
            }
            let Some(row) = row else {
                return Err(io::Error::other("no bound vote for the cited batch seat"));
            };
            let head = &row.detail.head;
            if self.names_head(head) {
                #[cfg(test)]
                let python = crate::test_python::command;
                #[cfg(not(test))]
                let python = || pg_worker_core::writer_families::python_command(None);
                if let Some(reason) = landing_vote::independent_dissent(
                    runs_dir,
                    head,
                    &row.detail.writer_families,
                    &python,
                )? {
                    return Err(io::Error::other(reason));
                }
            }
            let applicable = self.names_head(head)
                && row.common.state == "accepted"
                && row.common.items.iter().any(|item| item.key == self.key);
            if !applicable {
                return Err(io::Error::other(
                    "cited batch review has no accepted vote for this item and head",
                ));
            }
            let Some((seat, kind)) = row
                .detail
                .seats
                .iter()
                .find(|seat| seat.run_id == *id)
                .and_then(|seat| {
                    row.detail
                        .counting_witness(seat, true)
                        .map(|kind| (seat, kind))
                })
            else {
                return Err(io::Error::other(
                    "cited batch seat has no eligible serving witness",
                ));
            };
            if cited["run_id"] != seat.run_id
                || cited["host"] != seat.computer
                || cited["native_writer_run"] != writer["run_id"]
                || !self.names_item(&cited)
            {
                return Err(io::Error::other("record identity mismatch"));
            }
            self.check_witness(&cited, seat, kind)?;
            check_scope(&cited, &row, seat)?;
            if seen.insert(seat.run_id.clone()) {
                seats.push(json!({"model":seat.served_model,"verdict":"pass",
                    "run_id":seat.run_id,"head":head,"witness_kind":kind}));
            }
        }
        Ok(if seats.is_empty() && !abstained {
            Value::Null
        } else {
            json!(seats)
        })
    }

    fn names_head(&self, head: &str) -> bool {
        self.head == head
            || self
                .head
                .as_array()
                .is_some_and(|heads| heads.iter().any(|value| value == head))
    }

    /// Bind a sole Keeper review candidate to its citation before following its writer link.
    fn bound_writer<'a>(&self, id: &str, records: &'a [(String, Value)]) -> Option<&'a str> {
        let [(host, candidate)] = records else {
            return None;
        };
        let writer = candidate["native_writer_run"].as_str()?;
        if candidate["run_id"] != id || candidate["host"] != *host || candidate["role"] != "review"
        {
            return None;
        }
        self.names_item(candidate).then_some(writer)
    }

    /// A cited review must name the item directly or in its bounded batch roster.
    fn names_item(&self, review: &Value) -> bool {
        review["item_key"] == self.key
            || review["item_keys"].as_array().is_some_and(|keys| {
                keys.len() <= record::MAX_ITEM_KEYS
                    && keys.contains(&json!(self.key))
                    && keys
                        .iter()
                        .all(|key| key.as_str().is_some_and(record::valid_item_key))
            })
    }
}

/// Bind optional scope metadata to the exact range, roster and repository in the vote.
fn check_scope(
    review: &Value,
    vote: &chain_record::Receipt<chain_record::Vote>,
    seat: &chain_record::Seat,
) -> io::Result<()> {
    let items: BTreeSet<_> = vote
        .common
        .items
        .iter()
        .map(|item| item.key.as_str())
        .collect();
    let roster = &review["item_keys"];
    let item_matches =
        |value: &Value| value.is_null() || value.as_str().is_some_and(|key| items.contains(key));
    if !item_matches(&review["item_key"])
        || !item_matches(&review["completion"]["item"])
        || (!roster.is_null()
            && !roster.as_array().is_some_and(|keys| {
                keys.len() <= record::MAX_ITEM_KEYS
                    && keys
                        .iter()
                        .map(Value::as_str)
                        .collect::<Option<BTreeSet<_>>>()
                        .as_ref()
                        == Some(&items)
            }))
    {
        return Err(io::Error::other("record identity mismatch"));
    }
    let verdict_binding = &review["request"]["verdict_binding"];
    if !verdict_binding.is_null()
        && ((!review["item_key"].is_null() && review["item_key"] != verdict_binding["key"])
            || !verdict_binding["key"]
                .as_str()
                .is_some_and(|key| items.contains(key))
            || verdict_binding["seat_run"] != seat.run_id
            || verdict_binding["head"] != seat.through)
    {
        return Err(io::Error::other("review verdict binding mismatch"));
    }
    if [
        &vote.detail.basis["diff_base"],
        &review["review_base"],
        &review["review_binding"]["base_sha"],
    ]
    .into_iter()
    .any(|value| !value.is_null() && value != &seat.from)
    {
        return Err(io::Error::other("review diff base mismatch"));
    }
    if !repository_matches(review, &vote.common.repository, &seat.computer) {
        return Err(io::Error::other("review repository mismatch"));
    }
    Ok(())
}

/// Compare the forge slug and resolve the checked review's host-specific repository ID.
fn repository_matches(review: &Value, repository: &str, host: &str) -> bool {
    let matches = |slug: &Value| {
        slug.as_str()
            .is_some_and(|slug| slug.eq_ignore_ascii_case(repository))
    };
    if !review["repository"].is_null() && !matches(&review["repository"]) {
        return false;
    }
    let checked = &review["checked_review_repository"];
    if checked.is_null() || matches(checked) {
        return true;
    }
    let Some(id) = checked.as_str() else {
        return false;
    };
    let path =
        crate::site::config::resolve_hosts_path(&|key| std::env::var(key).ok()).or_else(|| {
            std::env::var_os("HOME").map(|home| {
                pg_worker_core::host_projection::config_dir(Path::new(&home)).join("hosts.json")
            })
        });
    let Some(path) = path else {
        return false;
    };
    pg_worker_core::hosts::HostRegistry::load(&path)
        .ok()
        .is_some_and(|registry| {
            registry
                .resolve(host)
                .and_then(|host| host.repos.get(id))
                .and_then(|repo| pg_worker_core::lane_repo::parse(&repo.remote))
                .is_some_and(|repo| repo.path.eq_ignore_ascii_case(repository))
        })
}

/// Load one local run through the Keeper's filesystem trust boundary.
fn read_record(runs_dir: &Path, run: &str) -> io::Result<Value> {
    if !record::valid_run_id(run) {
        return Err(io::Error::other("invalid run id"));
    }
    let file = match record_file::open_owned(runs_dir, &[run], "record.json", false, false) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Value::Null),
        Err(error) => return Err(io::Error::other(format!("run record unreadable: {error}"))),
    };
    let row: Value = serde_json::from_slice(&record_file::read_opened(file)?)?;
    if !row.is_object() {
        return Err(io::Error::other("run record is not a JSON object"));
    }
    Ok(row)
}
