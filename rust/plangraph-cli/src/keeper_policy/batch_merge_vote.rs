//! Batch review evidence for a merge close. Ordinary citations use Keeper's existing path.
use pg_worker_core::{
    lane_repo,
    run::{
        chain_record::{batch_vote, batch_vote_entries, judge_batch_vote, BatchVoteDecision},
        record::valid_run_id,
        record_file,
    },
};
use pyo3::{prelude::*, types::PyDict};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
pub(super) struct Request {
    local_runs: Option<PathBuf>,
    local_host: Option<String>,
    mirror: Option<PathBuf>,
    uid: u32,
    repo: PathBuf,
    key: String,
    review_binding: Option<Value>,
    heads: BTreeSet<String>,
    writers: BTreeSet<String>,
    allow_cli_reported: bool,
}

#[derive(Default, Serialize)]
pub(super) struct Answer {
    blocked: bool,
    seats: Vec<Value>,
}

impl Request {
    /// Find a marked writer result in the configured local or mirrored run records.
    fn writers_with_votes(&self) -> BTreeSet<(String, String)> {
        let local = self
            .local_runs
            .as_deref()
            .zip(self.local_host.as_deref())
            .map(|(root, host)| (root.to_path_buf(), host.to_owned()));
        let mirror = self
            .mirror
            .iter()
            .flat_map(|root| directories(root))
            .map(|(host, root)| (root, host));
        local
            .into_iter()
            .chain(mirror)
            .flat_map(|(root, host)| {
                directories(&root)
                    .filter_map(move |(id, dir)| {
                        if !valid_run_id(&id) {
                            return None;
                        }
                        let writer = record_file::read_json(&dir.join("record.json")).ok()?;
                        let matches = batch_vote_entries(&writer).any(|(_, row)| {
                            row["head"]
                                .as_str()
                                .is_some_and(|head| self.heads.contains(head))
                                && row["batch_vote"]["item_keys"]
                                    .as_array()
                                    .is_some_and(|keys| keys.iter().any(|key| key == &self.key))
                        });
                        matches.then(|| (host.clone(), id))
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Judge only batches for the merged head and verify counted seats with Keeper's own checks.
    pub(super) fn read(self) -> Answer {
        let candidates = self.writers_with_votes();
        if candidates.is_empty() {
            return Answer::default();
        }
        let Ok(repo) = lane_repo::destination(&self.repo, "origin") else {
            return Answer::default();
        };
        Python::attach(|py| self.verified(py, &repo.path, candidates)).unwrap_or_default()
    }

    /// Use the configured adapter for ownership, ambiguity, and passing-seat checks.
    fn verified(
        &self,
        py: Python<'_>,
        repository: &str,
        candidates: BTreeSet<(String, String)>,
    ) -> PyResult<Answer> {
        let json_module = py.import("json")?;
        let family = py
            .import("plangraph.review.family")?
            .getattr("model_family")?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(
            "local_runs",
            self.local_runs.as_ref().map(|path| path.to_string_lossy()),
        )?;
        kwargs.set_item("local_host", &self.local_host)?;
        kwargs.set_item("uid", self.uid)?;
        let adapter = py
            .import("plangraph.keeper.evidence_spawner")?
            .getattr("SpawnerRecordAdapter")?
            .call(
                (self.mirror.as_ref().map(|dir| dir.to_string_lossy()),),
                Some(&kwargs),
            )?;
        let read = |host: &str, id: &str| -> Option<Value> {
            let record = adapter.call_method1("record", (host, id)).ok()?;
            serde_json::from_str(
                &json_module
                    .call_method1("dumps", (record,))
                    .ok()?
                    .extract::<String>()
                    .ok()?,
            )
            .ok()
        };
        let kwargs = PyDict::new(py);
        kwargs.set_item("allow_cli_reported", self.allow_cli_reported)?;
        kwargs.set_item("require_diff_head", true)?;
        let mut answer = Answer::default();
        let mut counted = BTreeMap::new();
        for (host, id) in candidates {
            let Some(writer) = read(&host, &id) else {
                continue;
            };
            if writer["host"] != host || writer["run_id"] != id || writer["origin_receipt"] == true
            {
                continue;
            }
            for (id, row) in batch_vote_entries(&writer) {
                let Some(head) = row["head"]
                    .as_str()
                    .filter(|head| self.heads.contains(*head))
                else {
                    continue;
                };
                let Some(vote) = batch_vote(&writer, id, head).filter(|vote| {
                    vote.binding.repository.eq_ignore_ascii_case(repository)
                        && vote.binding.item_keys.contains(&self.key)
                }) else {
                    continue;
                };
                let mut seats = Vec::new();
                for seat in vote.seats {
                    let (Some(id), Some(host)) = (seat["run_id"].as_str(), seat["host"].as_str())
                    else {
                        continue;
                    };
                    let Some(record) = read(host, id).filter(|row| row["origin_receipt"] != true)
                    else {
                        continue;
                    };
                    let eligible =
                        |model: &str| family.call1((model,)).ok()?.extract::<String>().ok();
                    let Some(family) = record["served_model"]
                        .as_str()
                        .and_then(eligible)
                        .filter(|family| record["served_family"] == family.as_str())
                    else {
                        continue;
                    };
                    match judge_batch_vote(&vote, id, Some(&record), head, &self.writers, &family) {
                        BatchVoteDecision::Blocks => answer.blocked = true,
                        BatchVoteDecision::Counts(_) => {
                            // The vote's roster binds the item to the review's parent writer.
                            // The seat checker still verifies the seat's own stored item and diff.
                            let item = json!({"key":record["item_key"],"run_ids":json!([id]).to_string(),"review_binding":self.review_binding});
                            let item = json_module.call_method1("loads", (item.to_string(),))?;
                            if let Ok(verified) =
                                adapter.call_method("review_seats", (item, head, ""), Some(&kwargs))
                            {
                                let encoded: String =
                                    json_module.call_method1("dumps", (verified,))?.extract()?;
                                if let Ok([seat]) = serde_json::from_str::<[Value; 1]>(&encoded) {
                                    if seat["run_id"] == id
                                        && seat["model"] == record["served_model"]
                                        && read(host, id).as_ref() == Some(&record)
                                    {
                                        seats.push((id, seat));
                                    }
                                }
                            }
                        }
                        BatchVoteDecision::NoEvidence => {}
                    }
                }
                if seats.len() == vote.seats.len() {
                    counted.extend(
                        seats
                            .into_iter()
                            .map(|(id, seat)| ((head.to_owned(), id.to_owned()), seat)),
                    );
                }
            }
        }
        answer.seats = counted.into_values().collect();
        Ok(answer)
    }
}

/// Discover possible evidence only in actual child directories.
fn directories(root: &Path) -> impl Iterator<Item = (String, PathBuf)> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            entry
                .file_type()
                .ok()?
                .is_dir()
                .then(|| (entry.file_name().into_string().ok(), entry.path()))
                .and_then(|(name, path)| Some((name?, path)))
        })
}
