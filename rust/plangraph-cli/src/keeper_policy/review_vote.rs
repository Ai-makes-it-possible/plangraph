//! Read a cited exact-head chain vote for the Keeper's spawner evidence adapter.
use pg_worker_core::run::{
    chain_record::{self, Witness},
    record, record_file,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
};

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
}

impl Request {
    /// Give legacy runs to the existing reader and name any chain refusal.
    pub(crate) fn read(self) -> Value {
        self.read_seats().unwrap_or_else(|error| {
            json!({"reason": format!("review requires a readable accepted chain vote: {error}")})
        })
    }

    /// Verify the writer binding before converting the receipt into Keeper seat evidence.
    fn read_seats(self) -> io::Result<Value> {
        let candidates = self.records.as_deref();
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
        let mut found = false;
        let (mut seats, mut seen) = (Vec::new(), BTreeSet::new());
        for id in &self.runs {
            let local_chain = chain_record::present(state, id)?;
            let cited = match (local_chain, candidates) {
                (true, _) | (_, None) => read_record(state, id)?,
                (false, Some([(_, candidate)])) => candidate.clone(),
                (false, Some(_)) if batch => {
                    return Err(io::Error::other("ambiguous batch review citation"));
                }
                (false, Some(_)) => continue,
            };
            let parent = cited["native_writer_run"].as_str();
            let parent_chain = match parent.filter(|run| record::valid_run_id(run)) {
                Some(run) => chain_record::present(state, run)?,
                None => false,
            };
            let batch_seat = chain_record::is_batch_seat(&cited);
            if !local_chain && !parent_chain && !batch_seat {
                continue;
            }
            if !local_chain && candidates.is_some_and(|rows| self.bound_writer(id, rows).is_none())
            {
                return Err(io::Error::other("batch review citation identity mismatch"));
            }
            let parent_record = parent.map(|run| read_record(state, run)).transpose()?;
            let writer = parent_record.as_ref().unwrap_or(&cited);
            if writer["run_id"] != parent.unwrap_or(id) {
                return Err(io::Error::other("writer run id mismatch"));
            }
            let Some(row) = chain_record::review_vote(state, writer)? else {
                // A raw batch seat still requires its writer's vote. A writer
                // citation alone is also used for runs that never reach a vote.
                found |= batch_seat;
                continue;
            };
            found = true;
            let head = row.detail.head;
            if self.head != head
                && !self
                    .head
                    .as_array()
                    .is_some_and(|heads| heads.contains(&json!(head)))
            {
                continue;
            }
            if row.common.state == "accepted"
                && row.common.items.iter().any(|item| item.key == self.key)
            {
                for seat in row.detail.seats {
                    let Some(kind) = row.detail.witnesses.get(&seat.run_id) else {
                        continue;
                    };
                    if parent.map_or(!self.seat_only, |_| seat.run_id == *id)
                        && (self.allow_cli_reported || *kind == Witness::Witnessed)
                        && seen.insert(seat.run_id.clone())
                    {
                        seats.push(json!({"model":seat.served_model,"verdict":"pass",
                            "run_id":seat.run_id,"head":head,"witness_kind":kind}));
                    }
                }
            }
        }
        if !found {
            return Ok(Value::Null);
        }
        if seats.is_empty() {
            return Err(io::Error::other("no eligible seat for this item and head"));
        }
        Ok(json!(seats))
    }

    /// Bind a sole Keeper review candidate to its citation before following its writer link.
    fn bound_writer<'a>(&self, id: &str, records: &'a [(String, Value)]) -> Option<&'a str> {
        let [(host, candidate)] = records else {
            return None;
        };
        let writer = candidate["native_writer_run"].as_str()?;
        if candidate["run_id"] != id
            || candidate["host"] != *host
            || candidate["role"] != "review"
            || (self.require_diff_head && candidate["head_sha"] != self.head)
        {
            return None;
        }
        if candidate["item_key"] == self.key
            || candidate["item_keys"].as_array().is_some_and(|keys| {
                keys.len() <= record::MAX_ITEM_KEYS
                    && keys.contains(&json!(self.key))
                    && keys
                        .iter()
                        .all(|key| key.as_str().is_some_and(record::valid_item_key))
            })
        {
            return Some(writer);
        }
        None
    }
}

/// Load one local run without mistaking a missing mirror for a corrupt record.
fn read_record(state: &Path, run: &str) -> io::Result<Value> {
    let directory = record::run_dir(state, run).map_err(io::Error::other)?;
    match record_file::read_json(&directory.join("record.json")) {
        Ok(record) => Ok(record),
        Err(record_file::ReadError::Missing) => Ok(Value::Null),
        Err(record_file::ReadError::Invalid) => Err(io::Error::other("run record unreadable")),
    }
}
