//! Add a batch review only after the exact seat passes Keeper's ordinary witness checks.
use crate::batch_vote_sources::{Index, Sources};
use pg_worker_core::{
    lane_repo,
    run::chain_record::{judge_batch_vote, value_roster},
};
use pyo3::{prelude::*, types::PyDict};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::PathBuf};

#[derive(Deserialize)]
pub(super) struct Request {
    #[serde(flatten)]
    sources: Sources,
    repo: PathBuf,
    key: String,
    review_binding: Option<Value>,
    heads: BTreeSet<String>,
    writers: BTreeSet<String>,
    index: Option<Index>,
    writer_runs: Option<Vec<String>>,
}

#[derive(Serialize)]
pub(super) struct Answer {
    index: Index,
    seats: Vec<Value>,
}

impl Request {
    pub(super) fn read(mut self) -> Answer {
        let index = self
            .index
            .take()
            .unwrap_or_else(|| self.sources.index(self.writer_runs.as_deref()));
        let seats = lane_repo::destination(&self.repo, "origin")
            .ok()
            .and_then(|repo| Python::attach(|py| self.verified(py, &repo.path, &index)).ok())
            .unwrap_or_default();
        Answer { index, seats }
    }

    fn verified(&self, py: Python<'_>, repository: &str, index: &Index) -> PyResult<Vec<Value>> {
        let json_module = py.import("json")?;
        let family = py
            .import("plangraph.review.family")?
            .getattr("model_family")?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("local_runs", &self.sources.local_runs)?;
        kwargs.set_item("local_host", &self.sources.local_host)?;
        kwargs.set_item("uid", self.sources.uid)?;
        let adapter = py
            .import("plangraph.keeper.evidence_spawner")?
            .getattr("SpawnerRecordAdapter")?
            .call((&self.sources.mirror,), Some(&kwargs))?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("allow_cli_reported", true)?;
        kwargs.set_item("require_diff_head", true)?;
        let mut seats = Vec::new();
        for head in &self.heads {
            let Some(writers) = index.get(head) else {
                continue;
            };
            if let Some(seat) = writers.iter().find_map(|writer| {
                self.sources
                    .with_vote(writer, repository, head, Some(&self.key), |vote, owner| {
                        let record = &owner.record;
                        if !value_roster(&record["item_keys"])?.contains(self.key.as_str()) {
                            return None;
                        }
                        let model = record["served_model"].as_str()?;
                        let family = family.call1((model,)).ok()?.extract::<String>().ok()?;
                        if record["served_family"] != family
                            || !judge_batch_vote(vote, record, &self.writers, &family, |attempt| {
                                owner.artifact(attempt)
                            })
                        {
                            return None;
                        }
                        let run = record["run_id"].as_str()?;
                        let item = json!({"key": self.key, "run_ids": json!([run]).to_string(),
                                      "review_binding": self.review_binding});
                        let item = json_module
                            .call_method1("loads", (item.to_string(),))
                            .ok()?;
                        let verified = adapter
                            .call_method("review_seats", (item, head, ""), Some(&kwargs))
                            .ok()?;
                        let encoded: String = json_module
                            .call_method1("dumps", (verified,))
                            .ok()?
                            .extract()
                            .ok()?;
                        let [seat]: [Value; 1] = serde_json::from_str(&encoded).ok()?;
                        (seat["run_id"] == run
                            && seat["model"] == model
                            && self.sources.same_owner(owner))
                        .then_some(seat)
                    })
            }) {
                seats.push(seat);
            }
        }
        Ok(seats)
    }
}
