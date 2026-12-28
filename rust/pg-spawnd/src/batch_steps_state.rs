//! Private input binding and in-flight intent for the existing batch step list.
use super::{Admitted, Args};
use crate::{
    record_file::{open_record, MAX_RECORD_BYTES},
    step_runner::{step_name, Inputs, Limits, Runner, StageSink, StepActions},
    step_runner_log::StepLog,
};
use pg_worker_core::{
    batch_steps::{BatchSteps, ResultOf, Step, StepAttempt},
    run::{
        chain_record::{Admission, Receipt},
        record_io::atomic_write_private,
    },
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

const INPUTS: &str = "batch-steps-inputs.json";
const NEXT: &str = "batch-steps-next.json";
const INTENT: &str = "batch-steps-intent.json";

#[derive(Deserialize, PartialEq, Eq, Serialize)]
pub(super) struct Files {
    repo: PathBuf,
    request: PathBuf,
    request_sha256: String,
    steps: PathBuf,
    brief: PathBuf,
    brief_sha256: String,
}

#[derive(Deserialize, PartialEq, Eq, Serialize)]
struct Binding {
    files: Files,
    batch_key: String,
    repo_slug: String,
    origin: String,
    run_id: String,
    host: String,
    lane: String,
    items: Vec<String>,
    base: String,
    worktree: PathBuf,
}

impl Binding {
    /// Use the admitted paths and roster when replaying the saved steps.
    fn runner_inputs(&self) -> Result<Inputs, String> {
        Ok(Inputs {
            repo: self.repo_slug.clone(),
            batch_key: self.batch_key.clone(),
            items: self.items.clone(),
            base: self.base.clone(),
            brief: self
                .files
                .brief
                .to_str()
                .ok_or("brief path is not UTF-8")?
                .into(),
        })
    }
}

#[derive(Deserialize, Serialize)]
struct Checkpoint<I> {
    #[serde(flatten)]
    inputs: I,
    steps_sha256: String,
}

impl Checkpoint<Binding> {
    /// Require the checkpoint to belong to the current launch.
    fn verify(&self, expected: &Binding) -> Result<(), String> {
        if self.inputs != *expected {
            return Err(format!(
                "saved batch inputs differ from this invocation ({})",
                expected.files.steps.with_file_name(INPUTS).display()
            ));
        }
        Ok(())
    }
}

fn canonical(path: &Path, kind: &str) -> Result<PathBuf, String> {
    path.canonicalize()
        .map_err(|error| format!("{kind} {}: {error}", path.display()))
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open_record(path)?
        .take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(io::Error::other("file exceeds the record size limit"));
    }
    Ok(bytes)
}

fn read_optional(path: &Path, kind: &str) -> Result<Option<Vec<u8>>, String> {
    match read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{kind} {}: {error}", path.display())),
    }
}

fn decode<T: DeserializeOwned>(bytes: &[u8], path: &Path, kind: &str) -> Result<T, String> {
    serde_json::from_slice(bytes).map_err(|error| format!("{kind} {}: {error}", path.display()))
}

fn read_json<T: DeserializeOwned>(path: &Path, kind: &str) -> Result<Option<T>, String> {
    read_optional(path, kind)?
        .map(|bytes| decode(&bytes, path, kind))
        .transpose()
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn save(path: &Path, value: &impl Serialize, kind: &str) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    atomic_write_private(path, &bytes)
        .map_err(|error| format!("{kind} {}: {error}", path.display()))
}

impl Files {
    pub(super) fn open(args: &Args) -> Result<Self, String> {
        let repo = canonical(&args.repo, "repo")?;
        if repo != args.repo || !repo.is_dir() {
            return Err("--repo must name the canonical repository directory".into());
        }
        let request = canonical(&args.request, "request")?;
        let run_dir = request
            .parent()
            .ok_or("request needs a private run directory")?;
        let steps_dir = args.steps.parent().ok_or("steps file needs a directory")?;
        let name = args
            .steps
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("invalid steps filename")?;
        if request.file_name().and_then(|name| name.to_str()) != Some("native-request.json")
            || canonical(steps_dir, "steps directory")? != run_dir
        {
            return Err("request and steps file must be in the same private run directory".into());
        }
        if name.ends_with(".lock")
            || [
                INPUTS,
                NEXT,
                INTENT,
                "record.json",
                "native-request.json",
                "receipt.json",
                "launch-receipt.json",
                "landing-stop.json",
                "batch-steps-claim.json",
                "chain",
                "native.log",
                "native.last",
                "ledger.jsonl",
                "ledger.lock",
                "reviews",
                "worktree",
            ]
            .contains(&name)
        {
            return Err("steps filename is reserved for native run state".into());
        }
        let steps = run_dir.join(name);
        let brief = canonical(&args.brief, "brief")?;
        let request_bytes = read(&request).map_err(|error| format!("request: {error}"))?;
        let payload: serde_json::Value = serde_json::from_slice(&request_bytes)
            .map_err(|error| format!("request JSON: {error}"))?;
        let brief_bytes = read(&brief).map_err(|error| format!("brief: {error}"))?;
        if payload["prompt"].as_str().map(str::as_bytes) != Some(brief_bytes.as_slice()) {
            return Err("brief bytes differ from the native request prompt".into());
        }
        Ok(Self {
            repo,
            request,
            request_sha256: digest(&request_bytes),
            steps,
            brief,
            brief_sha256: digest(&brief_bytes),
        })
    }

    pub(super) fn open_runner(
        self,
        args: &Args,
        admitted: &Admitted,
        limits: Limits,
        actions: &mut dyn StepActions,
    ) -> Result<(Runner, BatchSink), String> {
        if admitted.base != args.base {
            return Err("requested base differs from the admitted base".into());
        }
        if admitted.items != args.items {
            return Err("ordered item keys differ from the admitted card".into());
        }
        let run_dir = self.request.parent().expect("validated run directory");
        if run_dir.file_name().and_then(|name| name.to_str()) != Some(admitted.run_id.as_str()) {
            return Err("request directory differs from the admitted run ID".into());
        }
        let binding_path = run_dir.join(INPUTS);
        let intent_path = run_dir.join(INTENT);
        let binding = Binding {
            files: self,
            batch_key: args.batch_key.clone(),
            repo_slug: admitted.repo_slug.to_ascii_lowercase(),
            origin: admitted.origin.clone(),
            run_id: admitted.run_id.clone(),
            host: admitted.host.clone(),
            lane: admitted.lane.clone(),
            items: args.items.clone(),
            base: args.base.clone(),
            worktree: admitted.worktree.clone(),
        };
        let inputs = binding.runner_inputs()?;
        let log = StepLog {
            path: binding.files.steps.clone(),
            journal_repo: admitted.journal.then(|| inputs.repo.clone()),
            item_keys: inputs.items.clone(),
            base: inputs.base.clone(),
        };
        let saved = read_checkpoint(&log.path, || read_json(&binding_path, "saved batch inputs"))?;
        let intent = read_json::<Intent>(&intent_path, "step intent")?;
        let mut sink = BatchSink {
            log,
            binding_path,
            intent_path,
            binding,
        };
        let runner = match saved {
            None if intent.is_none() && !admitted.standalone_resume => {
                let runner = Runner::new(inputs, limits);
                sink.record_checkpoint(runner.steps())?;
                runner
            }
            Some(SavedCheckpoint {
                checkpoint,
                steps,
                staged,
            }) => {
                checkpoint.verify(&sink.binding)?;
                let path = &sink.log.path;
                let runner = Runner::resume(inputs, limits, steps)
                    .map_err(|error| format!("steps file {}: {error}", path.display()))?;
                verify_worktree(runner.steps(), &sink.binding.worktree)?;
                if let Some(intent) = &intent {
                    settle_intent(&sink.intent_path, intent, &runner, actions)?;
                }
                if staged {
                    sink.record_checkpoint(runner.steps())?;
                } else if sink.binding_path.with_file_name(NEXT).is_file() {
                    sink.log
                        .deliver_last(runner.steps(), crate::landing_journal::deliver);
                }
                runner
            }
            None if intent.is_none() && admitted.standalone_resume => {
                return Err("saved batch checkpoint missing for standalone resume".into());
            }
            _ => {
                return Err(format!(
                    "unbound steps file or intent for {}",
                    sink.log.path.display()
                ))
            }
        };
        Ok((runner, sink))
    }
}

struct SavedCheckpoint {
    checkpoint: Checkpoint<Binding>,
    steps: BatchSteps,
    staged: bool,
}

/// Read the published or staged bytes that match the durable checkpoint digest.
fn read_checkpoint(
    path: &Path,
    binding: impl FnOnce() -> Result<Option<Checkpoint<Binding>>, String>,
) -> Result<Option<SavedCheckpoint>, String> {
    let published = read_optional(path, "steps file")?;
    if let Some(bytes) = published.as_deref() {
        refuse_old_version(bytes, path)?;
    }
    let checkpoint = match binding()? {
        Some(checkpoint) => checkpoint,
        None if published.is_none() => return Ok(None),
        None => {
            return Err(format!(
                "missing or unbound batch checkpoint for {}",
                path.display()
            ))
        }
    };
    let matches = |bytes: &[u8]| digest(bytes) == checkpoint.steps_sha256;
    let had_published = published.is_some();
    let (bytes, staged) = if let Some(bytes) = published.filter(|bytes| matches(bytes)) {
        (bytes, false)
    } else {
        let bytes = read_optional(&path.with_file_name(NEXT), "staged steps file")?
            .filter(|bytes| matches(bytes))
            .ok_or_else(|| {
                let reason = if had_published {
                    "steps file digest differs from the saved batch inputs"
                } else {
                    "bound steps file is missing"
                };
                format!("{reason}: {}", path.display())
            })?;
        refuse_old_version(&bytes, path)?;
        (bytes, true)
    };
    let steps = decode(&bytes, path, "steps file")?;
    Ok(Some(SavedCheckpoint {
        checkpoint,
        steps,
        staged,
    }))
}

/// Recognize version 1 without reading its retired step rows.
fn refuse_old_version(bytes: &[u8], path: &Path) -> Result<(), String> {
    #[derive(Deserialize)]
    struct Header {
        version: u32,
    }
    if serde_json::from_slice::<Header>(bytes).is_ok_and(|header| header.version == 1) {
        return Err(format!(
            "The run in {} was started by an older program and must be started new.",
            path.display()
        ));
    }
    Ok(())
}

/// Verify the same checkpoint bytes the runner would resume before acting on the claim.
pub fn claim_checkpoint(
    record_path: &Path,
    owner: Option<&Value>,
    admission: &Receipt<Admission>,
    limits: Limits,
) -> Result<Option<Runner>, String> {
    let checkpoint = read_json::<Checkpoint<Binding>>(
        &record_path.with_file_name(INPUTS),
        "saved batch inputs",
    )?;
    let pinned = owner
        .and_then(|row| row["batch_steps_file"].as_str())
        .map(Path::new);
    let steps = checkpoint
        .as_ref()
        .map(|saved| saved.inputs.files.steps.clone())
        .or_else(|| pinned.map(Path::to_path_buf))
        .unwrap_or_else(|| record_path.with_file_name("batch-steps.json"));
    let parent = |path: &Path| {
        path.parent()
            .ok_or_else(|| "batch checkpoint path has no run directory".to_owned())
            .and_then(|dir| canonical(dir, "run directory"))
    };
    let steps_dir = parent(&steps)?;
    if let Some(pinned) = pinned {
        if pinned.file_name() != steps.file_name() || parent(pinned)? != steps_dir {
            return Err("writer run is bound to a different steps file".into());
        }
    }
    let record_dir = parent(record_path)?;
    if steps_dir != record_dir {
        return Err("batch checkpoint steps are outside the admitted run directory".into());
    }
    let Some(saved) = read_checkpoint(&steps, || Ok(checkpoint))? else {
        return if owner.is_none_or(|row| row["batch_steps_file"].is_null()) {
            Ok(None)
        } else {
            Err("missing or unbound batch checkpoint".into())
        };
    };
    let run_id = &admission.common.writer_run_id;
    let owner = owner
        .filter(|row| row["run_id"] == *run_id)
        .ok_or("batch checkpoint does not belong to the writer run")?;
    if [
        record_path.parent().and_then(Path::file_name),
        record_dir.file_name(),
    ]
    .into_iter()
    .any(|name| name.and_then(|name| name.to_str()) != Some(run_id.as_str()))
    {
        return Err("batch checkpoint directory differs from the admitted run ID".into());
    }
    let request = record_path.with_file_name("native-request.json");
    let card: Value = read_json::<Value>(&request, "native request")?
        .ok_or("native request missing for the batch checkpoint")?;
    let pins = &card["card"]["batch_steps"];
    let text = |value: &Value, field: &str| {
        value[field]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("batch checkpoint has no {field}"))
    };
    let args = Args {
        repo: text(owner, "repo")?.into(),
        batch_key: text(pins, "batch_key")?,
        items: admission
            .common
            .items
            .iter()
            .map(|item| item.key.clone())
            .collect(),
        base: admission.detail.base_commit.clone(),
        brief: saved.checkpoint.inputs.files.brief.clone(),
        steps,
        request,
    };
    let binding = Binding {
        files: Files::open(&args)?,
        batch_key: args.batch_key,
        repo_slug: admission.common.repository.to_ascii_lowercase(),
        origin: text(pins, "origin")?,
        run_id: run_id.clone(),
        host: text(owner, "host")?,
        lane: admission.detail.branch.clone(),
        items: args.items,
        base: args.base,
        worktree: text(owner, "cwd")?.into(),
    };
    saved.checkpoint.verify(&binding)?;
    let runner = Runner::resume(binding.runner_inputs()?, limits, saved.steps)?;
    verify_worktree(runner.steps(), &binding.worktree)?;
    Ok(Some(runner))
}

fn verify_worktree(steps: &BatchSteps, expected: &Path) -> Result<(), String> {
    for row in &steps.rows {
        if let Step::Worktree {
            result: ResultOf::Completed { output },
            ..
        } = &row.step
        {
            if Path::new(&output.worktree) != expected {
                return Err("recorded worktree differs from the admitted worktree".into());
            }
        }
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Intent {
    step: String,
    step_index: usize,
    attempt: u32,
}

impl Intent {
    /// Match an intent to the exact persisted attempt.
    fn matches(&self, row: &StepAttempt) -> bool {
        needs_intent(&self.step)
            && step_name(&row.step) == self.step
            && row.stage.step_index == self.step_index
            && row.stage.attempt == self.attempt
    }
}

fn needs_intent(step: &str) -> bool {
    matches!(
        step,
        "worktree" | "write" | "review" | "fix" | "push" | "handover"
    )
}

fn remove_intent(path: &Path) -> Result<(), String> {
    fs::remove_file(path).map_err(|error| format!("clear step intent {}: {error}", path.display()))
}

fn settle_intent(
    path: &Path,
    intent: &Intent,
    runner: &Runner,
    actions: &mut dyn StepActions,
) -> Result<(), String> {
    // The intent is for the last published row, since a later attempt cannot begin before cleanup.
    let completed = runner
        .steps()
        .rows
        .last()
        .is_some_and(|row| intent.matches(row));
    if completed {
        return remove_intent(path);
    }
    if runner.pending(&intent.step, intent.step_index, intent.attempt)
        && actions.recover_attempt(&intent.step)?
    {
        // Keep the intent until the reconciled step is saved.
        return Ok(());
    }
    Err(format!(
        "uncertain {} at step {} attempt {}; retained intent {}",
        intent.step,
        intent.step_index,
        intent.attempt,
        path.display()
    ))
}

pub(super) struct BatchSink {
    pub(super) log: StepLog,
    binding_path: PathBuf,
    intent_path: PathBuf,
    binding: Binding,
}

impl BatchSink {
    fn record_checkpoint(&mut self, steps: &BatchSteps) -> Result<(), String> {
        self.log.record_bound(steps, |bytes| {
            if bytes.len() as u64 > MAX_RECORD_BYTES {
                return Err("steps file exceeds the record size limit".into());
            }
            // Keep the bound bytes available until the public step list has been replaced.
            let next = self.binding_path.with_file_name(NEXT);
            atomic_write_private(&next, bytes)
                .map_err(|error| format!("stage step list: {error}"))?;
            let checkpoint = Checkpoint {
                inputs: &self.binding,
                steps_sha256: digest(bytes),
            };
            save(&self.binding_path, &checkpoint, "batch inputs not saved")?;
            Ok(())
        })?;
        match fs::remove_file(self.binding_path.with_file_name(NEXT)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("remove staged steps: {error}")),
        }
    }
}

impl StageSink for BatchSink {
    fn before_attempt(
        &mut self,
        step: &str,
        step_index: usize,
        attempt: u32,
    ) -> Result<(), String> {
        if needs_intent(step) {
            save(
                &self.intent_path,
                &Intent {
                    step: step.into(),
                    step_index,
                    attempt,
                },
                "step intent not saved",
            )?;
        }
        Ok(())
    }

    /// Clear the saved intent while retaining the checkpoint before this review.
    fn defer_review(&mut self) -> Result<(), String> {
        remove_intent(&self.intent_path)
    }

    fn record(&mut self, steps: &BatchSteps) -> Result<(), String> {
        self.record_checkpoint(steps)?;
        if steps
            .rows
            .last()
            .is_some_and(|row| needs_intent(step_name(&row.step)))
        {
            remove_intent(&self.intent_path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(root: &Path, run: &Path, name: &str) -> Args {
        Args {
            repo: fs::canonicalize(root.join("repo")).unwrap(),
            batch_key: "fixture".into(),
            items: vec!["demo:ONE".into()],
            base: "1".repeat(40),
            brief: root.join("brief.md"),
            steps: run.join(name),
            request: run.join("native-request.json"),
        }
    }

    #[test]
    fn steps_files_cannot_replace_any_run_directory_artifact() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run = root.join("run-fixture");
        fs::create_dir_all(&run).unwrap();
        fs::create_dir(root.join("repo")).unwrap();
        fs::write(root.join("brief.md"), "brief\n").unwrap();
        fs::write(
            run.join("native-request.json"),
            serde_json::json!({"prompt":"brief\n"}).to_string(),
        )
        .unwrap();
        for name in [
            "chain",
            "native.log",
            "native.last",
            "ledger.jsonl",
            "ledger.lock",
            "reviews",
            "worktree",
        ] {
            let error = Files::open(&args(root, &run, name))
                .err()
                .unwrap_or_else(|| panic!("reserved name {name} accepted"));
            assert!(error.contains("reserved"), "{name}: {error}");
        }
        assert!(Files::open(&args(root, &run, "steps.json")).is_ok());
    }
}
