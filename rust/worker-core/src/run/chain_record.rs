//! Typed, owner-local records for the steps of a writer run.
use super::{record::run_dir, record_file::read_json, record_io};
use chrono::{DateTime, Utc};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, fs, io, path::Path};

/// An item in admission order and its Keeper revision, when known on a legacy launch.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Item {
    pub key: String,
    #[serde(deserialize_with = "nullable")]
    pub revision: Option<u64>,
}

/// Keep required nullable fields distinct from accidentally omitted fields.
fn nullable<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(deserializer)
}

/// The identity carried by every step in a writer run.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Run {
    pub batch_id: String,
    pub writer_run_id: String,
    pub repository: String,
    pub items: Vec<Item>,
}

/// One atomically published step, with step-specific fields at the top level.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Record<T> {
    pub schema: u32,
    pub attempt: u64,
    #[serde(flatten)]
    pub run: Run,
    pub time: DateTime<Utc>,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(flatten)]
    pub step: T,
}

/// A typed step identifies its one current file within the chain directory.
pub trait Step: Serialize + DeserializeOwned {
    const FILE: &'static str;
}

/// Associate a step type with its file name.
macro_rules! step {
    ($type:ident, $file:literal) => {
        impl Step for $type {
            const FILE: &'static str = $file;
        }
    };
}

/// The feeder's selection and authorization to start.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Pick {
    pub wish: Value,
    pub card_digest: String,
    pub brief_digest: String,
    pub created: DateTime<Utc>,
    pub expires: DateTime<Utc>,
    pub start_given_by: String,
}
step!(Pick, "pick");

/// The launcher's binding to the claim, writer computer and base.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Admission {
    pub claimant: String,
    pub epochs: BTreeMap<String, u64>,
    pub computer: String,
    pub branch: String,
    pub base: String,
}
step!(Admission, "admission");

/// The writer's checked commit and saved step.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Write {
    pub exact_head: String,
    pub basis: Value,
    pub gate_results: Value,
    pub check_stamp: String,
    pub saved_step: String,
}
step!(Write, "write");

/// Actionable findings counted in one independently parsed seat answer.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Counts {
    pub high: usize,
    pub med: usize,
    pub low: usize,
}

/// An exact comparison within the writer head.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Range {
    pub base: String,
    pub head: String,
}

/// One completed reader's vote.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Seat {
    pub computer: String,
    pub run_id: String,
    pub served_family: String,
    pub range: Range,
    pub verdict: String,
    pub findings: Counts,
    #[serde(deserialize_with = "nullable")]
    pub guarded_path_sentence: Option<String>,
}

/// A seat whose comparison still awaits a reader.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct WaitingSeat {
    pub range: Range,
    pub position: u8,
    pub reason: String,
    pub next_try: DateTime<Utc>,
}

/// Results of the independent comparisons on the exact writer head.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Vote {
    pub exact_head: String,
    pub basis: Value,
    pub seats: Vec<Seat>,
    pub waiting: Vec<WaitingSeat>,
}
step!(Vote, "vote");

/// The writer's handoff or the controller's queue result.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Landing {
    pub number: u64,
    pub reviewed_head: String,
    #[serde(deserialize_with = "nullable")]
    pub merge_run_id: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub merge_commit: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub merge_time: Option<DateTime<Utc>>,
    pub since: DateTime<Utc>,
}
step!(Landing, "landing");

/// A landing update owned by the controller.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(transparent)]
pub struct LandingQueue(pub Landing);
step!(LandingQueue, "landing-queue");

/// Proof of an activation on one computer.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Activation {
    pub computer: String,
    pub contains_merge_commit: bool,
    pub activation: String,
    pub revision: String,
    pub acceptance_digest: String,
    pub goals: BTreeMap<String, GoalAnswer>,
    pub watch_start: DateTime<Utc>,
    pub watch_end: DateTime<Utc>,
}

/// The activation's answer for a goal.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalAnswer {
    Passed,
    Failed,
    Unclear,
}

/// Installed activations in the run.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Install {
    pub activations: Vec<Activation>,
}
step!(Install, "install");

/// A goal's proof and its source reference.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Proof {
    pub line: String,
    pub reference: String,
}

/// Keeper's closing or reopening result.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Outcome {
    pub missing_goals: Vec<String>,
    pub proofs: BTreeMap<String, Proof>,
}
step!(Outcome, "outcome");

/// Check the common envelope against the requested writer run.
fn validate<T>(record: &Record<T>, writer_run_id: &str) -> io::Result<()> {
    let run = &record.run;
    let repository = run.repository.split('/').collect::<Vec<_>>();
    if record.schema != 1
        || record.attempt == 0
        || run.writer_run_id != writer_run_id
        || run.batch_id.is_empty()
        || repository.len() != 2
        || repository.iter().any(|part| part.is_empty())
        || record.state.trim().is_empty()
        || (!matches!(
            record.state.as_str(),
            "picked"
                | "admitted"
                | "written"
                | "accepted"
                | "handed over"
                | "queued"
                | "merged"
                | "installed"
                | "done"
        ) && record
            .reason
            .as_deref()
            .is_none_or(|reason| reason.trim().is_empty()))
        || run
            .items
            .iter()
            .any(|item| !super::record::valid_item_key(&item.key))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid chain record",
        ));
    }
    Ok(())
}

/// Return the current step from the local run directory or a previously verified owner copy.
pub fn read<T: Step>(state: &Path, writer_run_id: &str) -> io::Result<Option<Record<T>>> {
    let dir = run_dir(state, writer_run_id).map_err(io::Error::other)?;
    read_path(
        &dir.join("chain").join(format!("{}.json", T::FILE)),
        writer_run_id,
    )
}

/// Require a complete record of the known schema before exposing a step.
fn read_path<T: Step>(path: &Path, writer_run_id: &str) -> io::Result<Option<Record<T>>> {
    use super::record_file::ReadError;
    let value = match read_json(path) {
        Ok(value) => value,
        Err(ReadError::Missing) => return Ok(None),
        Err(ReadError::Invalid) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unreadable chain record",
            ));
        }
    };
    let record = serde_json::from_value(value).map_err(io::Error::other)?;
    validate(&record, writer_run_id)?;
    Ok(Some(record))
}

/// Publish a step and retain its earlier attempts. Identical content keeps the current time.
pub fn write<T: Step>(
    state: &Path,
    run: Run,
    status: String,
    reason: Option<String>,
    step: T,
) -> io::Result<()> {
    let dir = run_dir(state, &run.writer_run_id)
        .map_err(io::Error::other)?
        .join("chain");
    record_io::ensure_private_dir(&dir)?;
    let lock = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(format!("{}.lock", T::FILE)))?;
    lock.lock()?;
    let path = dir.join(format!("{}.json", T::FILE));
    let prior = read_path::<T>(&path, &run.writer_run_id)?;
    let mut record = Record {
        schema: 1,
        attempt: 1,
        run,
        time: Utc::now(),
        state: status,
        reason,
        step,
    };
    if let Some(prior) = prior {
        let time = record.time;
        record.time = prior.time;
        record.attempt = prior.attempt;
        if serde_json::to_value(&record)? == serde_json::to_value(&prior)? {
            return Ok(());
        }
        record.time = time;
        record.attempt = prior
            .attempt
            .checked_add(1)
            .ok_or_else(|| io::Error::other("chain attempt overflow"))?;
        validate(&record, &record.run.writer_run_id)?;
        let archived = dir.join(format!("{}-{}.json", T::FILE, prior.attempt));
        record_io::atomic_write_private(&archived, &serde_json::to_vec(&prior)?)?;
    }
    validate(&record, &record.run.writer_run_id)?;
    record_io::atomic_write_private(&path, &serde_json::to_vec(&record)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_records_keep_idempotent_attempts_and_refuse_incomplete_records() {
        let state = tempfile::tempdir().unwrap();
        let run = Run {
            batch_id: "run-example".into(),
            writer_run_id: "run-example".into(),
            repository: "example/project".into(),
            items: vec![Item {
                key: "project:ITEM".into(),
                revision: Some(3),
            }],
        };
        let save = |head: &str| {
            write(
                state.path(),
                run.clone(),
                "accepted".into(),
                None,
                Vote {
                    exact_head: head.into(),
                    basis: serde_json::json!({}),
                    seats: vec![],
                    waiting: vec![],
                },
            )
            .unwrap();
        };
        save("first");
        let first = read::<Vote>(state.path(), &run.writer_run_id)
            .unwrap()
            .unwrap();
        save("first");
        let replay = read::<Vote>(state.path(), &run.writer_run_id)
            .unwrap()
            .unwrap();
        assert_eq!(replay.attempt, 1);
        assert_eq!(replay.time, first.time);
        save("second");
        let second = read::<Vote>(state.path(), &run.writer_run_id)
            .unwrap()
            .unwrap();
        assert_eq!(second.attempt, 2);
        assert_eq!(second.step.exact_head, "second");
        let dir = run_dir(state.path(), &run.writer_run_id)
            .unwrap()
            .join("chain");
        assert!(dir.join("vote-1.json").is_file());
        for field in ["schema", "items", "waiting"] {
            let mut value = serde_json::to_value(&second).unwrap();
            value.as_object_mut().unwrap().remove(field);
            record_io::atomic_write_private(&dir.join("vote.json"), value.to_string().as_bytes())
                .unwrap();
            assert!(
                read::<Vote>(state.path(), &run.writer_run_id).is_err(),
                "{field}"
            );
        }
    }
}
