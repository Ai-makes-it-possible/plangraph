//! Only a marked batch review takes this branch of the land queue.
use super::judge::{sentences, Votes};
use pg_worker_core::{
    run::chain_record::{
        batch_review_answer, batch_vote, batch_vote_entries, judge_batch_vote, BatchVoteDecision,
    },
    writer_families::keeper_family_table,
};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, DirEntry},
    process::Command,
};

#[derive(Default)]
pub(super) struct Records {
    writers: Vec<Value>,
    seats: HashMap<String, Value>,
}

impl Records {
    /// Keep just the writer results and named review records that may enter this branch.
    pub(super) fn remember(&mut self, run: &DirEntry, record: Value) {
        let writer = record["role"] == "implement" && batch_vote_entries(&record).next().is_some();
        let seat = record["role"] == "review" && record["native_writer_run"].is_string();
        if !writer && !seat {
            return;
        }
        let name = run.file_name();
        let Some(id) = name.to_str() else { return };
        if record["run_id"] != id
            || !run.file_type().is_ok_and(|kind| kind.is_dir())
            || !fs::symlink_metadata(run.path().join("record.json"))
                .is_ok_and(|meta| meta.is_file())
        {
            return;
        }
        if writer {
            self.writers.push(record);
        } else {
            self.seats.insert(id.into(), record);
        }
    }

    /// Find the marked results for this repository and exact head.
    fn entries<'a>(
        &'a self,
        repo: &'a str,
        head: &'a str,
    ) -> impl Iterator<Item = (&'a Value, &'a str)> {
        self.writers.iter().flat_map(move |writer| {
            batch_vote_entries(writer)
                .filter(move |(_, entry)| {
                    entry["head"] == head
                        && entry["batch_vote"]["repository"]
                            .as_str()
                            .is_some_and(|name| name.eq_ignore_ascii_case(repo))
                })
                .map(move |(run, _)| (writer, run))
        })
    }

    /// Select the batch branch even when the marked result later fails validation.
    pub(super) fn has(&self, repo: &str, head: &str) -> bool {
        self.entries(repo, head).next().is_some()
    }

    /// Resolve batch serving identity with Keeper's family table before applying the shared judge.
    pub(super) fn count(
        &self,
        repo: &str,
        head: &str,
        writers: &BTreeSet<String>,
        python: &dyn Fn() -> Command,
    ) -> Result<Votes, String> {
        let entries: Vec<_> = self
            .entries(repo, head)
            .filter_map(|(writer, run)| batch_vote(writer, run, head))
            .collect();
        let names: Vec<_> = entries
            .iter()
            .flat_map(|vote| vote.seats)
            .filter_map(|seat| self.seats.get(seat["run_id"].as_str()?))
            .flat_map(|record| [&record["served_family"], &record["served_model"]])
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if names.is_empty() {
            return Ok(Votes::default());
        }
        let table = keeper_family_table(&names, python)?;
        let mut result = Votes::default();
        for vote in entries {
            let mut accepted = Vec::new();
            for seat in vote.seats {
                let run = seat["run_id"].as_str().unwrap_or_default();
                let record = self.seats.get(run);
                let family = record
                    .and_then(|record| {
                        let family = table.canonical.get(record["served_family"].as_str()?)?;
                        let model = table.canonical.get(record["served_model"].as_str()?)?;
                        (family == model && table.registered.contains(family))
                            .then_some(family.as_str())
                    })
                    .unwrap_or_default();
                match judge_batch_vote(&vote, run, record, head, writers, family) {
                    BatchVoteDecision::Blocks => result.high = true,
                    BatchVoteDecision::Counts(_) => {
                        accepted
                            .extend(record.and_then(|review| batch_review_answer(seat, review)));
                    }
                    BatchVoteDecision::NoEvidence => {}
                }
            }
            if accepted.len() == vote.seats.len() {
                result.counting = true;
                result
                    .sentences
                    .extend(accepted.iter().flat_map(|answer| sentences(answer)));
            }
        }
        Ok(result)
    }
}
