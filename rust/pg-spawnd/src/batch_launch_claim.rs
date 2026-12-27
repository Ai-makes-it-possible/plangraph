//! Acquire a batch's claim on the placed host before registering or opening the writer.
use self::pending::PendingClaim;
use super::batch_services::{handoff, requested_claimant, Grant, Services};
use crate::{errors::ToolError, lane_admit::AdmissionDeadline, placement::Args};
use pg_worker_core::{
    lockfile,
    run::{
        chain_record::{self, Admission, Common, Item, Receipt},
        record::valid_run_id,
        record_io::ensure_private_dir,
    },
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const CLAIM_LIMIT: Duration = Duration::from_secs(10 * 60);

/// Admit the roster and claim its epochs while registration holds the per-batch lock.
pub(crate) fn admit(
    state: &Path,
    args: &Args,
    deadline: AdmissionDeadline,
    check: impl FnOnce(&Path, &Args, Instant) -> Result<Args, ToolError>,
) -> Result<Args, String> {
    let run = args["registration_run_id"]
        .as_str()
        .ok_or("missing launch run id")?;
    let prompt = args["prompt"].as_str().ok_or("missing batch prompt")?;
    let launch = LaunchKey::from_request(&args["card"], prompt)?;
    let keys = pg_worker_core::writer_batch_input::card_keys(&args["card"], None)?;
    let items = pg_spawnd::lane_guard::launch_keys(prompt, &keys)?;
    if items.len() != 1 {
        return Err("batch-steps requires exactly one item".into());
    }
    let presented = handoff(&args["card"], &items)?;
    pending::recover_batch(state, &launch, deadline.end)?;
    if Instant::now() >= deadline.work {
        return Err(pg_spawnd::lane_launch::ADMISSION_TIMEOUT.into());
    }
    let (receipt, admitted) = with_admission(
        state,
        &launch,
        || {
            let admitted =
                check(state, args, deadline.work).map_err(crate::lane_admit::admission_message)?;
            if admitted["card"]["item_keys"] != json!(items) {
                return Err("launcher roster changed during claim admission".into());
            }
            let receipt = start(
                state,
                &admitted["card"],
                &launch,
                run,
                &items,
                presented,
                deadline,
            )?;
            Ok((receipt, admitted))
        },
        |saved| replayable(state, saved, &args["card"], &items, deadline.end),
    )?;
    let mut result = admitted.ok_or("batch registered during lane admission")?;
    let card = result.get_mut("card").expect("batch card");
    card["admission_run_id"] = json!(receipt.common.writer_run_id);
    Ok(result)
}

enum LaunchKey<'a> {
    Batch(&'a str),
    Implicit(String),
}

impl<'a> LaunchKey<'a> {
    fn from_request(card: &'a Value, prompt: &str) -> Result<Self, String> {
        if let Some(value) = card.get("batch_id") {
            return value
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= 160 && !id.chars().any(char::is_control))
                .map(Self::Batch)
                .ok_or_else(|| "invalid batch_id".into());
        }
        // The adapter creates a fresh run ID on each call. The original card and prompt
        // identify an implicit retry without conflating distinct requests for the same roster.
        let mut request = json!([card, prompt]);
        request.sort_all_objects();
        let digest =
            Sha256::digest(serde_json::to_vec(&request).map_err(|error| error.to_string())?);
        Ok(Self::Implicit(format!("{digest:x}")))
    }

    fn bindings<'b>(&'b self, run: &'b str) -> (&'b str, Option<&'b str>) {
        match self {
            Self::Batch(id) => (id, None),
            Self::Implicit(key) => (run, Some(key)),
        }
    }

    fn matches(&self, batch: &str, implicit: Option<&str>) -> bool {
        match self {
            Self::Batch(id) => implicit.is_none() && *id == batch,
            Self::Implicit(key) => implicit == Some(key.as_str()),
        }
    }
}

/// Name the lock used before claiming a batch and by maintenance of an unpublished admission.
pub(super) fn lock_path(state: &Path, batch: &str, implicit: Option<&str>) -> PathBuf {
    let name = match implicit {
        Some(key) => format!("implicit-{:x}.lock", Sha256::digest(key.as_bytes())),
        None => format!("{:x}.lock", Sha256::digest(batch.as_bytes())),
    };
    state.join("run-lifecycle/batch-admission-locks").join(name)
}

/// Fence one batch across its claim transaction, including registration or rollback.
pub(crate) fn lock_launch(
    state: &Path,
    card: &Value,
    prompt: &str,
    deadline: Instant,
) -> Result<Option<lockfile::LockGuard>, String> {
    if !card["batch_steps"].is_object() {
        return Ok(None);
    }
    let launch = LaunchKey::from_request(card, prompt)?;
    let (batch, implicit) = launch.bindings("");
    let path = lock_path(state, batch, implicit);
    ensure_private_dir(path.parent().expect("batch lock directory"))
        .map_err(|error| error.to_string())?;
    lockfile::lock_for(
        &path,
        CLAIM_LIMIT.min(deadline.saturating_duration_since(Instant::now())),
    )
    .map(Some)
    .map_err(|error| format!("batch admission lock: {error}"))
}

/// Use the same identity checks on the launcher replay and on batch-steps entry.
pub(super) fn bind(
    receipt: &Receipt<Admission>,
    card: &Value,
    items: &[String],
) -> Result<(), String> {
    let pins = &card["batch_steps"];
    let epochs = handoff(card, items)?;
    if !matches!(receipt.common.state.as_str(), "admitted" | "released")
        || pins["repo"]
            .as_str()
            .is_none_or(|repo| !repo.eq_ignore_ascii_case(&receipt.common.repository))
        || pins["base"] != receipt.detail.base_commit
        || card["push_ref"] != receipt.detail.branch
        || !receipt.common.items.iter().map(|item| &item.key).eq(items)
        || requested_claimant(card, items)?.is_some_and(|name| name != receipt.detail.claimant)
        || receipt
            .detail
            .launch_claimed
            .as_ref()
            .is_some_and(|keys| keys.is_empty() != epochs.is_some())
        || epochs.is_some_and(|grants| {
            grants
                .iter()
                .any(|grant| receipt.detail.epochs.get(&grant.key) != Some(&grant.epoch))
        })
    {
        return Err("saved launcher admission differs from the batch request".into());
    }
    Ok(())
}

/// Do one claim transaction per batch ID within the writer host's run state.
fn with_admission<T>(
    state: &Path,
    launch: &LaunchKey<'_>,
    start: impl FnOnce() -> Result<(Receipt<Admission>, T), String>,
    verify: impl FnOnce(&Receipt<Admission>) -> Result<bool, String>,
) -> Result<(Receipt<Admission>, Option<T>), String> {
    if let Some(receipt) = existing(state, launch)? {
        if verify(&receipt)? {
            return Ok((receipt, None));
        }
    }
    let (receipt, result) = start()?;
    Ok((receipt, Some(result)))
}

/// Return an abandoned admission before retrying a batch whose record was never published.
fn replayable(
    state: &Path,
    receipt: &Receipt<Admission>,
    card: &Value,
    items: &[String],
    deadline: Instant,
) -> Result<bool, String> {
    use pg_spawnd::record_file::{read_json, ReadError};
    bind(receipt, card, items)?;
    let run = &receipt.common.writer_run_id;
    let path = pg_worker_core::run::record::run_dir(state, run)
        .map_err(|error| error.to_string())?
        .join("record.json");
    match read_json(&path) {
        Ok(_) => return Ok(true),
        Err(ReadError::Invalid) => return Err(format!("invalid admission run record for {run}")),
        Err(ReadError::Missing) => {}
    }
    super::claim_watch::abort(
        state,
        run,
        card,
        items,
        "writer registration did not finish",
        deadline,
    )?;
    Ok(false)
}

/// Find the one active local admission for this batch.
fn existing(state: &Path, launch: &LaunchKey<'_>) -> Result<Option<Receipt<Admission>>, String> {
    let mut active = None;
    for path in crate::records::run_record_paths(state) {
        let Some(run) = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .filter(|id| valid_run_id(id))
        else {
            continue;
        };
        let Some(receipt) = chain_record::read::<Admission>(state, run)
            .map_err(|error| format!("batch admission for {run} is unreadable: {error}"))?
        else {
            continue;
        };
        if !launch.matches(
            &receipt.common.batch_id,
            receipt.detail.implicit_launch.as_deref(),
        ) || receipt.common.state == "released"
            || !chain_record::owned(state, run, false)
                .contains_key(<Admission as chain_record::Step>::FILE)
        {
            continue;
        }
        if active.replace(receipt).is_some() {
            return Err("multiple admissions found for one batch launch".into());
        }
    }
    Ok(active)
}

/// Find the active admission for a named launch, including one still being registered.
pub(crate) fn saved_run(
    state: &Path,
    card: &Value,
    prompt: &str,
) -> Result<Option<String>, String> {
    if !card["batch_steps"].is_object() {
        return Ok(None);
    }
    let launch = LaunchKey::from_request(card, prompt)?;
    let Some(receipt) = existing(state, &launch)? else {
        return Ok(None);
    };
    let keys = pg_worker_core::writer_batch_input::card_keys(card, None)?;
    let items = pg_spawnd::lane_guard::launch_keys(prompt, &keys)?;
    bind(&receipt, card, &items)?;
    Ok(Some(receipt.common.writer_run_id))
}

/// Resolve the launcher bindings and write the Keeper epochs before any writer is opened.
fn start(
    state: &Path,
    card: &Value,
    launch: &LaunchKey<'_>,
    run: &str,
    items: &[String],
    presented: Option<Vec<Grant>>,
    deadline: AdmissionDeadline,
) -> Result<Receipt<Admission>, String> {
    let (batch, implicit) = launch.bindings(run);
    let pins = &card["batch_steps"];
    let text = |value: &Value| {
        value
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .ok_or("incomplete batch launch pins")
    };
    let repo = text(&pins["repo"])?.to_ascii_lowercase();
    let base = text(&pins["base"])?;
    let branch = text(&card["push_ref"])?;
    let repository = PathBuf::from(text(&card["repo"])?);
    let git = |args: &[&str]| {
        let output = pg_worker_core::host_command::capture_before(
            pg_worker_core::workspace_resolver::git_command(&repository).args(args),
            Duration::from_secs(60),
            Some(deadline.work),
        )
        .map_err(|error| format!("writer admission reading Git: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "writer admission Git {} failed: {}",
                args[0],
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    if !pg_worker_core::fast_check_stamp::is_lane_target(&branch)
        || git(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ])? != base
        || pg_worker_core::lane_repo::destination_before(
            &repository,
            "origin",
            Some(deadline.work),
        )?
        .path
            != repo
        || pins["origin"] != git(&["remote", "get-url", "origin"])?
    {
        return Err(
            "claim admission requires the pinned base and lane of the registered origin".into(),
        );
    }
    git(&["check-ref-format", &branch])?;
    let host = crate::worker_liveness::registry()
        .ok()
        .map(|registry| registry.self_host().id.clone())
        .or_else(|| std::env::var("PLANGRAPH_HOST_NAME").ok())
        .unwrap_or_else(pg_spawnd::session::local_hostname);
    let service = services(repo.clone(), batch, base.clone(), run, repository);
    let own = presented.is_none();
    let requested = requested_claimant(card, items)?;
    let claimant = match (requested, own) {
        (Some(name), false) => name.to_owned(),
        _ => service.principal(Some(deadline.work))?,
    };
    if requested.is_some_and(|name| name != claimant) {
        return Err(format!(
            "Keeper claim on {}: holder differs from the authenticated login",
            items.join(", ")
        ));
    }
    let finish = |grants: &[Grant]| {
        let revisions = Services::admission_revisions(items, &claimant, grants, deadline.work)?;
        if Instant::now() >= deadline.work {
            return Err("writer admission timed out before saving the Keeper revisions".into());
        }
        let receipt = Receipt {
            common: Common {
                schema: chain_record::SCHEMA,
                batch_id: batch.into(),
                writer_run_id: run.into(),
                repository: repo.clone(),
                items: items
                    .iter()
                    .cloned()
                    .zip(revisions)
                    .map(|(key, revision)| Item { key, revision })
                    .collect(),
                time: chrono::Utc::now(),
                attempt: 1,
                state: "admitted".into(),
                reason: None,
            },
            detail: Admission {
                claimant: claimant.clone(),
                implicit_launch: implicit.map(str::to_owned),
                launch_claimed: Some(items.iter().filter(|_| own).cloned().collect()),
                epochs: grants
                    .iter()
                    .map(|grant| (grant.key.clone(), grant.epoch))
                    .collect(),
                branch,
                base_commit: base.clone(),
                computer: host,
                reserved_head: None,
            },
        };
        chain_record::write(state, &receipt).map_err(|error| error.to_string())?;
        Ok(receipt)
    };
    if let Some(grants) = presented {
        finish(&grants)
    } else {
        let pending = PendingClaim {
            batch_id: batch.into(),
            implicit_launch: implicit.map(str::to_owned),
            repository: repo.clone(),
            base: base.clone(),
            claimant: claimant.clone(),
            items: items.to_vec(),
            request: Services::new_claim_request(),
            grants: None,
        };
        pending.acquire(state, run, &service, deadline, finish)
    }
}

/// Share the Keeper CLI implementation between launch, runner confirmation and daemon renewal.
pub(super) fn services(
    repo: String,
    batch: &str,
    base: String,
    run: &str,
    repo_dir: PathBuf,
) -> Services {
    Services {
        repo,
        batch: batch.into(),
        base,
        run_id: run.into(),
        repo_dir,
        tool_path: std::env::var("PATH").unwrap_or_default(),
        claim_path: PathBuf::new(),
        ci: PathBuf::new(),
        train: PathBuf::new(),
    }
}

#[cfg(test)]
#[path = "batch_launch_claim_regression_tests.rs"]
mod regression_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Barrier,
    };

    #[test]
    /// Probe and sandbox refusals precede registration, and a host capacity refusal requeues.
    fn placed_launch_refusals_reach_requeue() {
        let overflow = include_str!("../../../src/plangraph/spawner/overflow.py");
        let launch = overflow.split_once("async def native_spawn(").unwrap().1;
        let registration = launch.find("await asyncio.to_thread(lane_admit").unwrap();
        let probe_refusal = launch.find("if probe.returncode:").unwrap();
        let sandbox_refusal = launch
            .find("return self.save_refusal(SpawnRefused(reason)")
            .unwrap();
        let start = launch.find("binary, 'native-writer'").unwrap();
        assert!(
            probe_refusal < registration && sandbox_refusal < registration && registration < start
        );
        assert!(launch[start..].contains("dict(abort=record)"));
        let queue = overflow
            .split_once("def native_queue_card(")
            .unwrap()
            .1
            .split_once("async def native_spawn(")
            .unwrap()
            .0;
        assert!(queue.contains("return lane_admit(service, card, options.get('prompt', ''))"));
        let dispatch = include_str!("../../../src/plangraph/spawner/seat_spawn.py");
        let requeue = dispatch
            .split_once("except WriterPlaceUnavailable as exc:")
            .unwrap()
            .1;
        let readmit = requeue
            .find("self.admit_spawn, options, card=card")
            .unwrap();
        assert!(readmit < requeue.find("if queued :=").unwrap());
    }

    #[test]
    /// A broken admission blocks the caller before another claim can be requested.
    fn unreadable_admission_names_the_run() {
        let state = tempfile::tempdir().unwrap();
        let chain = state.path().join("runs/run-unreadable/chain");
        std::fs::create_dir_all(&chain).unwrap();
        std::fs::write(chain.join("admission.json"), "{").unwrap();
        let refusal = with_admission::<()>(
            state.path(),
            &LaunchKey::Batch("pick-fixture"),
            || panic!("unreadable admission allowed another claim"),
            |_| Ok(true),
        )
        .unwrap_err();
        assert!(refusal.contains("run-unreadable"), "{refusal}");
    }

    #[test]
    /// Two callers share one claim, and a retry can return the run once it is registered.
    fn two_batch_callers_share_the_saved_launch() {
        let state = tempfile::tempdir().unwrap();
        let calls = AtomicUsize::new(0);
        let barrier = Barrier::new(2);
        let receipt = std::thread::scope(|scope| {
            let launch = |run: &str| {
                barrier.wait();
                let _lock = lock_launch(
                    state.path(),
                    &json!({"batch_steps":{}, "batch_id":"pick-fixture"}),
                    "fixture",
                    Instant::now() + CLAIM_LIMIT,
                )
                .unwrap();
                with_admission(
                    state.path(),
                    &LaunchKey::Batch("pick-fixture"),
                    || {
                        calls.fetch_add(1, Ordering::Relaxed);
                        let row = Receipt {
                            common: Common {
                                schema: 1,
                                batch_id: "pick-fixture".into(),
                                writer_run_id: run.into(),
                                repository: "fixture/repo".into(),
                                items: vec![Item {
                                    key: "demo:ONE".into(),
                                    revision: "r1".into(),
                                }],
                                time: chrono::Utc::now(),
                                attempt: 1,
                                state: "admitted".into(),
                                reason: None,
                            },
                            detail: Admission {
                                launch_claimed: Default::default(),
                                implicit_launch: None,
                                claimant: "fixture-principal".into(),
                                epochs: [("demo:ONE".into(), 7)].into(),
                                computer: "fixture-worker".into(),
                                branch: "refs/heads/lane/fixture".into(),
                                base_commit: "1".repeat(40),
                                reserved_head: None,
                            },
                        };
                        chain_record::write(state.path(), &row).unwrap();
                        Ok((row, ()))
                    },
                    |_| Ok(true),
                )
                .unwrap()
                .0
            };
            let one = scope.spawn(move || launch("run-first"));
            let two = scope.spawn(move || launch("run-second"));
            let first = one.join().unwrap();
            assert_eq!(first, two.join().unwrap());
            first
        });
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        let run = &receipt.common.writer_run_id;
        let request = json!({"state": state.path(), "prompt": "Fixture\n\nPlan item: demo:ONE",
            "card": {"batch_id": "pick-fixture", "push_ref": receipt.detail.branch,
                "batch_steps": {"repo": receipt.common.repository, "base": receipt.detail.base_commit}},
            "launch":{"places":0, "record":{}}});
        assert_eq!(
            saved_run(
                state.path(),
                &request["card"],
                request["prompt"].as_str().unwrap()
            )
            .unwrap(),
            Some(run.clone())
        );
        let record = json!({"run_id": run, "status": "running", "run_kind": "native-codex"});
        let directory = pg_worker_core::run::record::run_dir(state.path(), run).unwrap();
        std::fs::write(directory.join("record.json"), record.to_string()).unwrap();
        let mut response = Vec::new();
        crate::lane_admit::execute(
            &["--state".into(), state.path().to_str().unwrap().into()],
            request.to_string().as_bytes(),
            &mut response,
        )
        .unwrap();
        let response: Value = serde_json::from_slice(&response).unwrap();
        assert_eq!(response["registration"], json!([record, false]));
        let mut released = receipt;
        released.common.state = "released".into();
        released.common.reason = Some("fixture release".into());
        released.common.attempt += 1;
        chain_record::write(state.path(), &released).unwrap();
        assert_eq!(
            saved_run(
                state.path(),
                &request["card"],
                request["prompt"].as_str().unwrap()
            )
            .unwrap(),
            None
        );
        let (replacement, ()) = with_admission(
            state.path(),
            &LaunchKey::Batch("pick-fixture"),
            || {
                let mut next = released.clone();
                next.common.writer_run_id = "run-replacement".into();
                next.common.state = "admitted".into();
                next.common.reason = None;
                next.common.attempt = 1;
                next.detail.epochs.insert("demo:ONE".into(), 8);
                chain_record::write(state.path(), &next).unwrap();
                Ok((next, ()))
            },
            |_| panic!("a released admission was reused"),
        )
        .map(|(row, started)| (row, started.unwrap()))
        .unwrap();
        assert_eq!(replacement.detail.epochs["demo:ONE"], 8);
    }
}

pub(super) mod pending {
    //! Save an unpublished claim request until its result is admitted or its epochs are returned.
    use super::{services, AdmissionDeadline, Grant, LaunchKey, Services, CLAIM_LIMIT};
    use crate::native_writer_host::batch_services::ClaimAnswer;
    use pg_spawnd::record_file::{read_json, ReadError};
    use pg_worker_core::{
        lockfile,
        run::{
            chain_record::{self, Admission},
            record::run_dir,
            record_io::atomic_write_private,
        },
    };
    use serde::{Deserialize, Serialize};
    use std::{
        path::{Path, PathBuf},
        time::{Duration, Instant},
    };

    #[derive(Deserialize, Serialize)]
    #[serde(deny_unknown_fields)]
    pub(super) struct PendingClaim {
        pub(super) batch_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub(super) implicit_launch: Option<String>,
        pub(super) repository: String,
        pub(super) base: String,
        pub(super) claimant: String,
        pub(super) items: Vec<String>,
        pub(super) request: String,
        pub(super) grants: Option<Vec<Grant>>,
    }

    fn receipt_path(state: &Path, run: &str) -> Result<PathBuf, String> {
        Ok(run_dir(state, run)
            .map_err(|error| error.to_string())?
            .join("pending-batch-claim.json"))
    }

    impl PendingClaim {
        pub(super) fn read(state: &Path, run: &str) -> Result<Option<Self>, String> {
            match read_json(&receipt_path(state, run)?) {
                Ok(value) => serde_json::from_value(value)
                    .map(Some)
                    .map_err(|error| format!("pending batch claim for {run}: {error}")),
                Err(ReadError::Missing) => Ok(None),
                Err(ReadError::Invalid) => {
                    Err(format!("pending batch claim for {run} is unreadable"))
                }
            }
        }

        pub(super) fn save(&self, state: &Path, run: &str) -> Result<(), String> {
            let bytes = serde_json::to_vec(self).map_err(|error| error.to_string())?;
            let path = receipt_path(state, run)?;
            atomic_write_private(&path, &bytes).map_err(|error| error.to_string())?;
            sync_parent(&path)
        }

        pub(super) fn remove(state: &Path, run: &str) -> Result<(), String> {
            let path = receipt_path(state, run)?;
            match std::fs::remove_file(&path) {
                Ok(()) => sync_parent(&path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error.to_string()),
            }
        }

        /// Publish the exact request before sending it, then save its granted epochs before reading
        /// the revision snapshot. The receipt survives even when the cleanup budget is exhausted.
        pub(super) fn acquire<T>(
            mut self,
            state: &Path,
            run: &str,
            service: &Services,
            deadline: AdmissionDeadline,
            commit: impl FnOnce(&[Grant]) -> Result<T, String>,
        ) -> Result<T, String> {
            self.save(state, run)?;
            let result = (|| {
                let answer = self.retry_claim(service, deadline.work)?;
                self.grants = Some(answer.grants);
                self.save(state, run)?;
                match answer.refusal {
                    Some(refusal) => Err(service.claim_refusal(refusal, deadline.work)),
                    None => commit(self.grants.as_deref().expect("acknowledged grants")),
                }
            })();
            match result {
                Ok(_) => {
                    // Once admission exists, maintenance can safely remove a surviving pending file.
                    let _ = Self::remove(state, run);
                }
                Err(ref error) => {
                    // Admission publication can report an error after its rename.
                    if self
                        .admission_published(state, run)
                        .is_ok_and(|published| !published)
                    {
                        self.release(state, run, service, deadline.end)
                            .map_err(|cleanup| {
                                format!("{error}; claim release failed: {cleanup}")
                            })?;
                    }
                }
            }
            result
        }

        /// A reused run ID can still have the admission for an earlier set of epochs.
        fn admission_published(&self, state: &Path, run: &str) -> Result<bool, String> {
            let Some(grants) = &self.grants else {
                return Ok(false);
            };
            let admission =
                chain_record::read::<Admission>(state, run).map_err(|error| error.to_string())?;
            Ok(admission.is_some_and(|row| {
                row.common.batch_id == self.batch_id
                    && row.detail.implicit_launch == self.implicit_launch
                    && row.common.repository == self.repository
                    && row.detail.claimant == self.claimant
                    && row.detail.epochs.len() == grants.len()
                    && row.detail.launch_claimed.as_ref().is_some_and(|owned| {
                        grants.iter().all(|grant| {
                            owned.contains(&grant.key)
                                && row.detail.epochs.get(&grant.key) == Some(&grant.epoch)
                        })
                    })
            }))
        }

        fn retry_claim(&self, service: &Services, work: Instant) -> Result<ClaimAnswer, String> {
            let end = work.min(Instant::now() + CLAIM_LIMIT);
            while Instant::now() < end {
                let result = service.request_claim(&self.items, &self.request, end);
                if !result.as_ref().is_err_and(|error| {
                    error.contains("timed out") || error.contains("curl_exit=28")
                }) {
                    return result;
                }
                std::thread::sleep(
                    end.saturating_duration_since(Instant::now())
                        .min(Duration::from_secs(2)),
                );
            }
            Err("Keeper claim timed out within writer admission".into())
        }

        /// The batch lock serializes this with publication and any replay of the original request.
        pub(super) fn release(
            mut self,
            state: &Path,
            run: &str,
            service: &Services,
            deadline: Instant,
        ) -> Result<(), String> {
            if self.grants.as_ref().is_some_and(Vec::is_empty) {
                return Self::remove(state, run);
            }
            if service.principal(Some(deadline))? != self.claimant {
                return Err(
                    "serving Keeper login does not match the pending batch claimant".into(),
                );
            }
            if self.grants.is_none() {
                let answer = service.request_claim(&self.items, &self.request, deadline)?;
                self.grants = Some(answer.grants);
                self.save(state, run)?;
            }
            for grant in self.grants.as_ref().expect("acknowledged grants") {
                service.release(grant, Some(deadline))?;
            }
            Self::remove(state, run)
        }

        fn service(&self, state: &Path, run: &str) -> Services {
            services(
                self.repository.clone(),
                &self.batch_id,
                self.base.clone(),
                run,
                state.into(),
            )
        }
    }

    fn sync_parent(path: &Path) -> Result<(), String> {
        std::fs::File::open(path.parent().expect("claim receipt directory"))
            .and_then(|file| file.sync_all())
            .map_err(|error| error.to_string())
    }

    /// Reconcile an interrupted launch before testing its claims for lane collisions.
    pub(super) fn recover_batch(
        state: &Path,
        launch: &LaunchKey<'_>,
        deadline: Instant,
    ) -> Result<(), String> {
        for path in crate::records::run_record_paths(state) {
            let Some(run) = path
                .parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .filter(|run| pg_worker_core::run::record::valid_run_id(run))
            else {
                continue;
            };
            if let Some(pending) = PendingClaim::read(state, run)?
                .filter(|row| launch.matches(&row.batch_id, row.implicit_launch.as_deref()))
            {
                recover(state, run, pending, deadline, |row| row.service(state, run))?;
            }
        }
        Ok(())
    }

    /// Maintenance may recover a pending claim only after the launcher lets go of the batch lock.
    pub(super) fn maintain(
        state: &Path,
        run: &str,
        deadline: Instant,
        service: impl FnOnce(&PendingClaim) -> Services,
    ) -> Result<(), String> {
        let Some(pending) = PendingClaim::read(state, run)? else {
            return Ok(());
        };
        let path = super::lock_path(state, &pending.batch_id, pending.implicit_launch.as_deref());
        let Some(_lock) = lockfile::try_lock(&path).map_err(|error| error.to_string())? else {
            return Ok(());
        };
        let Some(current) =
            PendingClaim::read(state, run)?.filter(|row| row.request == pending.request)
        else {
            return Ok(());
        };
        recover(state, run, current, deadline, service)
    }

    pub(in super::super) fn maintain_local(
        state: &Path,
        run: &str,
        deadline: Instant,
    ) -> Result<(), String> {
        maintain(state, run, deadline, |row| row.service(state, run))
    }

    /// Remove a published attempt's pending receipt, or return its unpublished grants.
    fn recover(
        state: &Path,
        run: &str,
        pending: PendingClaim,
        deadline: Instant,
        service: impl FnOnce(&PendingClaim) -> Services,
    ) -> Result<(), String> {
        if pending.admission_published(state, run)? {
            return PendingClaim::remove(state, run);
        }
        let service = service(&pending);
        pending.release(state, run, &service, deadline)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use pg_worker_core::host_command;
        use serde_json::json;
        use std::{fs, process::Command};

        /// A retry can take a new epoch before it replaces the previous run's released admission.
        #[test]
        fn late_keeper_snapshot_and_release_leave_a_recoverable_claim() {
            let root = tempfile::tempdir().unwrap();
            let state = root.path();
            let run = "run-fixture";
            let mut old_admission: chain_record::Receipt<Admission> = serde_json::from_value(json!({
                "schema": 1, "batch_id": "fixture", "writer_run_id": run, "repository": "demo/repo",
                "items": [{"key":"demo:ONE","revision":"r1"}], "time": chrono::Utc::now(),
                "attempt": 1, "state": "admitted", "claimant": "fixture",
                "epochs": {"demo:ONE": 6}, "launch_claimed": ["demo:ONE"],
                "computer": "fixture", "branch": "refs/heads/lane/fixture", "base_commit": "1".repeat(40),
            })).unwrap();
            chain_record::write(state, &old_admission).unwrap();
            old_admission.common.state = "released".into();
            old_admission.common.reason = Some("writer registration did not finish".into());
            old_admission.common.attempt = 2;
            chain_record::write(state, &old_admission).unwrap();
            let pending = PendingClaim {
                batch_id: "fixture".into(),
                implicit_launch: None,
                repository: "demo/repo".into(),
                base: "1".repeat(40),
                claimant: "fixture".into(),
                items: vec!["demo:ONE".into()],
                request: Services::new_claim_request(),
                grants: None,
            };
            let service = |pending: &PendingClaim| {
                let mut service = pending.service(state, run);
                service.tool_path = format!("{}:/usr/bin:/bin", state.display());
                service
            };
            crate::native_writer_host::batch_services::tests::write_keeper_fixture(
                state,
                r#"#!/bin/sh
    case "$1" in
    whoami) printf '%s\n' '{"name":"fixture"}';;
    claim-batch)
        test -s runs/run-fixture/pending-batch-claim.json || exit 98
        printf '%s\n' "$PG_IDEMPOTENCY_KEY" >> claims
        touch held
        printf '%s\n' '{"results":[{"key":"demo:ONE","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}]}';;
    snapshot) touch snapshot-request; sleep 20;;
    release)
        test "$PG_EPOCH" = 7 && test "$3" = demo:ONE || exit 97
        touch release-request
        if [ ! -f ready ]; then sleep 20; fi
        rm held
        printf '{}';;
    *) exit 99;;
    esac
    "#,
            );
            let now = Instant::now();
            // Leave time for each child to start when other fixtures are running.
            let deadline = AdmissionDeadline {
                work: now + Duration::from_secs(10),
                end: now + Duration::from_secs(20),
            };
            let keeper = service(&pending);
            let lock = super::super::lock_launch(
                state,
                &json!({"batch_id":"fixture","batch_steps":{}}),
                run,
                deadline.work,
            )
            .unwrap()
            .unwrap();
            let error = pending
                .acquire(state, run, &keeper, deadline, |_| {
                    let mut snapshot = Command::new(state.join("pg"));
                    snapshot.current_dir(state).arg("snapshot");
                    host_command::capture_before(
                        &mut snapshot,
                        Duration::from_secs(15),
                        Some(deadline.work),
                    )
                    .map(|_| ())
                    .map_err(|error| format!("Keeper snapshot: {error}"))
                })
                .unwrap_err();
            let snapshot_timeout = "Keeper snapshot: command timed out";
            assert!(error.contains(snapshot_timeout), "{error}");
            assert!(error.contains("claim release failed"), "{error}");
            assert!(state.join("held").exists());
            assert!(state.join("snapshot-request").exists(), "{error}");
            assert!(state.join("release-request").exists(), "{error}");
            let saved = PendingClaim::read(state, run).unwrap().unwrap();
            assert_eq!(saved.grants.unwrap()[0].epoch, 7);
            assert_eq!(
                chain_record::read::<Admission>(state, run).unwrap(),
                Some(old_admission)
            );
            assert!(!run_dir(state, run).unwrap().join("record.json").exists());

            fs::write(state.join("ready"), "").unwrap();
            let end = Instant::now() + Duration::from_secs(5);
            maintain(state, run, end, service).unwrap();
            assert!(
                state.join("held").exists(),
                "maintenance ran inside the launcher lock"
            );
            drop(lock);
            maintain(state, run, end, service).unwrap();
            maintain(state, run, end, service).unwrap();
            assert!(!state.join("held").exists());
            assert!(PendingClaim::read(state, run).unwrap().is_none());
            assert_eq!(
                fs::read_to_string(state.join("claims"))
                    .unwrap()
                    .lines()
                    .count(),
                1
            );
        }
    }
}
