//! Read a cited exact-head chain vote for the Keeper's spawner evidence adapter.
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

#[derive(Deserialize)]
pub(crate) struct Request {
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
    require_diff_head: bool,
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
        let Some(state) = self.state.as_deref() else {
            return if batch {
                Err(io::Error::other(
                    "writer state is unavailable to this adapter",
                ))
            } else {
                Ok(Value::Null)
            };
        };
        let (mut seats, mut seen) = (Vec::new(), BTreeSet::new());
        for id in &self.runs {
            let local_chain = chain_record::present(state, id)?;
            let cited = match (local_chain, candidates) {
                (true, _) | (_, None) => read_record(state, id)?,
                (false, Some([(_, candidate)])) => candidate.clone(),
                (false, Some(_)) => continue,
            };
            let Some(parent) = cited["native_writer_run"]
                .as_str()
                .filter(|_| cited["role"] == "review" && cited["origin_receipt"] != true)
            else {
                continue;
            };
            let parent_chain =
                record::valid_run_id(parent) && chain_record::present(state, parent)?;
            let batch_seat = chain_record::is_batch_seat(&cited);
            if !local_chain && !parent_chain && !batch_seat {
                continue;
            }
            if !local_chain && candidates.is_some_and(|rows| self.bound_writer(id, rows).is_none())
            {
                return Err(io::Error::other("record identity mismatch"));
            }
            let writer = read_record(state, parent)?;
            if writer["run_id"] != parent {
                return Err(io::Error::other("writer run id mismatch"));
            }
            let Some(row) = chain_record::trusted_review_vote(state, &writer)? else {
                return Err(io::Error::other("no bound vote for the cited batch seat"));
            };
            let head = &row.detail.head;
            if self.names_head(head)
                && (row.detail.seats.iter().any(|seat| seat.high > 0)
                    || pg_worker_core::landing_vote::independent_high(
                        state,
                        head,
                        &row.detail.writer_families,
                        &|| pg_worker_core::writer_families::python_command(None),
                    )?
                    .is_some())
            {
                return Err(io::Error::other(
                    "a completed independent review names a HIGH on this head",
                ));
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
            if seen.insert(seat.run_id.clone()) {
                seats.push(json!({"model":seat.served_model,"verdict":"pass",
                    "run_id":seat.run_id,"head":head,"witness_kind":kind}));
            }
        }
        Ok(if seats.is_empty() {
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

/// Load one local run through the Keeper's filesystem trust boundary.
fn read_record(state: &Path, run: &str) -> io::Result<Value> {
    if !record::valid_run_id(run) {
        return Err(io::Error::other("invalid run id"));
    }
    let file =
        match record_file::open_owned(&state.join("runs"), &[run], "record.json", false, false) {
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
