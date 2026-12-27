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
    state: PathBuf,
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
    /// Return null for legacy runs and an empty list for a refused chain vote.
    pub(crate) fn read(self) -> Value {
        self.read_seats().unwrap_or_else(|_| json!([]))
    }

    /// Verify the writer binding before converting the receipt into Keeper seat evidence.
    fn read_seats(self) -> io::Result<Value> {
        let mut found = false;
        let (mut seats, mut seen) = (Vec::new(), BTreeSet::new());
        for id in &self.runs {
            let directory = record::run_dir(&self.state, id).map_err(io::Error::other)?;
            let bound_writer = if has_chain(&directory)? {
                None
            } else if let Some(records) = &self.records {
                let Some(writer) = self.bound_writer(id, records) else {
                    continue;
                };
                Some(writer)
            } else {
                None
            };
            let cited = read_record(&self.state, id)?;
            found |= chain_record::is_batch_seat(&cited);
            let parent = cited["native_writer_run"].as_str().or(bound_writer);
            let writer_id = parent.unwrap_or(id);
            let directory = record::run_dir(&self.state, writer_id).map_err(io::Error::other)?;
            if !has_chain(&directory)? {
                continue;
            }
            found = true;
            let parent_record = parent
                .map(|run| read_record(&self.state, run))
                .transpose()?;
            let writer = parent_record.as_ref().unwrap_or(&cited);
            if writer["run_id"] != writer_id || writer["role"] != "implement" {
                return Err(io::Error::other("writer run id mismatch"));
            }
            let Some(row) = chain_record::review_vote_evidence(&self.state, writer)? else {
                continue;
            };
            let head = row.detail.vote.head;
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
                for seat in row.detail.vote.seats {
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
        Ok(if found { json!(seats) } else { Value::Null })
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

/// Detect a chain entry so that a broken link is still treated as chain evidence.
fn has_chain(directory: &Path) -> io::Result<bool> {
    match directory.join("chain").symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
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
