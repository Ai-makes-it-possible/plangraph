//! Read a cited exact-head chain vote for the Keeper's spawner evidence adapter.
use pg_worker_core::run::{chain_record, record, record_file};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{io, path::PathBuf};

#[derive(Deserialize)]
pub(crate) struct Request {
    state: PathBuf,
    runs: Vec<String>,
    key: String,
    head: Value,
}

impl Request {
    /// Return null for legacy runs and an empty list for a refused chain vote.
    pub(crate) fn read(self) -> Value {
        self.read_seats().unwrap_or_else(|_| json!([]))
    }

    /// Verify the writer binding before converting the receipt into Keeper seat evidence.
    fn read_seats(self) -> io::Result<Value> {
        let mut found = false;
        let mut seats = Vec::new();
        for id in self.runs {
            let Ok(directory) = record::run_dir(&self.state, &id) else {
                continue;
            };
            let read_record =
                |path: &std::path::Path| record_file::read_json(&path.join("record.json"));
            let mut writer = match read_record(&directory) {
                Ok(record) => record,
                Err(record_file::ReadError::Missing) => continue,
                Err(_) => return Err(io::Error::other("writer record unreadable")),
            };
            let directory = if let Some(parent) = writer["native_writer_run"].as_str() {
                let directory = record::run_dir(&self.state, parent).map_err(io::Error::other)?;
                writer = read_record(&directory)
                    .map_err(|_| io::Error::other("writer record unavailable"))?;
                directory
            } else {
                directory
            };
            match directory.join("chain").symlink_metadata() {
                Ok(_) => found = true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            }
            if writer["run_id"]
                .as_str()
                .is_none_or(|run| directory.file_name().is_none_or(|name| name != run))
            {
                return Err(io::Error::other("writer run id mismatch"));
            }
            let Some(row) = chain_record::review_vote(&self.state, &writer)? else {
                continue;
            };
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
                    if !seats.iter().any(|old: &Value| old["run_id"] == seat.run_id) {
                        seats.push(json!({"model":seat.served_model,"verdict":"pass","run_id":seat.run_id,"head":head}));
                    }
                }
            }
        }
        Ok(if found { json!(seats) } else { Value::Null })
    }
}
