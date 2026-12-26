//! Acquire a batch's claim on the placed host before registering or opening the writer.
use super::batch_services::{Grant, Services};
use crate::{errors::ToolError, placement::Args};
use pg_worker_core::{
    lockfile,
    run::{
        chain_record::{self, Admission, Common, Item, Receipt},
        record::{new_run_id, valid_run_id},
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

/// Serialize callers for a placed batch and return the saved run ID after a lost response.
pub(crate) fn admit(
    state: &Path,
    args: &Args,
    check: impl FnOnce(&Path, &Args) -> Result<Args, ToolError>,
) -> Result<Args, String> {
    let mut args = args.clone();
    let card = args
        .get_mut("card")
        .and_then(Value::as_object_mut)
        .ok_or("missing batch card")?;
    card.remove("admission_run_id");
    if !card.get("batch_steps").is_some_and(Value::is_object) {
        return check(state, &args).map_err(message);
    }
    let run = new_run_id();
    let batch = match card.get("batch_id") {
        Some(value) => value
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 160 && !id.chars().any(char::is_control))
            .ok_or("invalid batch_id")?
            .to_owned(),
        None => run.clone(),
    };
    let keys = pg_worker_core::writer_batch_input::card_keys(&args["card"], None)?;
    let items = pg_spawnd::lane_guard::launch_keys(
        args["prompt"].as_str().ok_or("missing batch prompt")?,
        &keys,
    )?;
    let (receipt, admitted) = with_admission(
        state,
        &batch,
        || {
            let admitted = check(state, &args).map_err(message)?;
            if admitted["card"]["item_keys"] != json!(items) {
                return Err("launcher roster changed during claim admission".into());
            }
            let receipt = start(state, &admitted["card"], &batch, &run, &items)?;
            Ok((receipt, admitted))
        },
        |saved| bind(saved, &args["card"], &items),
    )?;
    let mut result = admitted.unwrap_or(args);
    let card = result.get_mut("card").expect("batch card");
    card["admission_run_id"] = json!(receipt.common.writer_run_id);
    card["item_keys"] = json!(items);
    card["lane_admitted"] = json!(true);
    Ok(result)
}

/// Use the same identity checks on the launcher replay and on batch-steps entry.
pub(super) fn bind(
    receipt: &Receipt<Admission>,
    card: &Value,
    items: &[String],
) -> Result<(), String> {
    let pins = &card["batch_steps"];
    if !matches!(receipt.common.state.as_str(), "admitted" | "released")
        || pins["repo"]
            .as_str()
            .is_none_or(|repo| !repo.eq_ignore_ascii_case(&receipt.common.repository))
        || pins["base"] != receipt.detail.base_commit
        || card["push_ref"] != receipt.detail.branch
        || !receipt.common.items.iter().map(|item| &item.key).eq(items)
        || card["claimant"]
            .as_str()
            .is_some_and(|name| name != receipt.detail.claimant)
    {
        return Err("saved launcher admission differs from the batch request".into());
    }
    Ok(())
}

/// Do one claim transaction per batch ID within the writer host's run state.
fn with_admission<T>(
    state: &Path,
    batch: &str,
    start: impl FnOnce() -> Result<(Receipt<Admission>, T), String>,
    verify: impl FnOnce(&Receipt<Admission>) -> Result<(), String>,
) -> Result<(Receipt<Admission>, Option<T>), String> {
    let dir = state.join("run-lifecycle/batch-admission-locks");
    ensure_private_dir(&dir).map_err(|error| error.to_string())?;
    let digest = Sha256::digest(batch.as_bytes());
    let _lock = lockfile::lock_for(&dir.join(format!("{digest:x}.lock")), CLAIM_LIMIT)
        .map_err(|error| format!("batch admission lock: {error}"))?;
    if let Some(receipt) = existing(state, batch)? {
        verify(&receipt)?;
        return Ok((receipt, None));
    }
    let (receipt, result) = start()?;
    Ok((receipt, Some(result)))
}

/// Find the authoritative admission in a run directory, including one without a launch reply.
fn existing(state: &Path, batch: &str) -> Result<Option<Receipt<Admission>>, String> {
    let mut found = None;
    for path in crate::records::run_record_paths(state) {
        let Some(run) = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .filter(|id| valid_run_id(id))
        else {
            continue;
        };
        let Ok(Some(receipt)) = chain_record::read::<Admission>(state, run) else {
            continue;
        };
        if receipt.common.batch_id == batch && found.replace(receipt).is_some() {
            return Err("multiple admissions found for one batch_id".into());
        }
    }
    Ok(found)
}

/// Resolve the launcher bindings and write the Keeper epochs before any writer is opened.
fn start(
    state: &Path,
    card: &Value,
    batch: &str,
    run: &str,
    items: &[String],
) -> Result<Receipt<Admission>, String> {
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
        pg_worker_core::git::git(&repository, args).map_err(|error| error.to_string())
    };
    if !pg_worker_core::fast_check_stamp::is_lane_target(&branch)
        || git(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ])? != base
        || pg_worker_core::lane_repo::destination(&repository, "origin")?.path != repo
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
    let keeper_batch = format!("{repo}/{host}/{batch}");
    let service = services(repo.clone(), &keeper_batch, base.clone(), run, repository);
    let presented =
        pg_spawnd::lane_claim::presented(&card["claim_epochs"]).map_err(|error| error.message)?;
    let own = presented.is_empty();
    let claimant = service.principal()?;
    if card["claimant"]
        .as_str()
        .is_some_and(|name| name != claimant)
    {
        return Err("the authenticated Keeper login differs from the launch claimant".into());
    }
    let grants = if own {
        retry_claim(&service, items)?
    } else {
        if presented.len() != items.len() {
            return Err("claim epoch handoff differs from the batch roster".into());
        }
        items
            .iter()
            .map(|key| {
                presented
                    .get(key)
                    .copied()
                    .map(|epoch| Grant {
                        key: key.clone(),
                        epoch,
                    })
                    .ok_or_else(|| format!("claim epoch handoff is missing {key}"))
            })
            .collect::<Result<_, _>>()?
    };
    let result = (|| {
        let revisions = Services::admission_revisions(items, &claimant, &grants)?;
        let receipt = Receipt {
            common: Common {
                schema: chain_record::SCHEMA,
                batch_id: batch.into(),
                writer_run_id: run.into(),
                repository: repo,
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
                claimant,
                epochs: grants
                    .iter()
                    .map(|grant| (grant.key.clone(), grant.epoch))
                    .collect(),
                branch,
                base_commit: base,
                computer: host,
                reserved_head: None,
            },
        };
        chain_record::write(state, &receipt).map_err(|error| error.to_string())?;
        Ok(receipt)
    })();
    if result.is_err() && own {
        for grant in &grants {
            if let Err(error) = service.release(grant) {
                eprintln!("batch claim release alarm: {}: {error}", grant.key);
            }
        }
    }
    result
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
        adoption: None,
    }
}

/// Retry a timed-out Keeper request with its original request key within the launch budget.
fn retry_claim(service: &Services, items: &[String]) -> Result<Vec<Grant>, String> {
    let start = Instant::now();
    loop {
        let remaining = CLAIM_LIMIT.saturating_sub(start.elapsed());
        if remaining < Duration::from_secs(1) {
            return Err("Keeper claim timed out after ten minutes".into());
        }
        let result = service.claim_new(items, false, remaining.as_secs().min(45));
        let timed_out = result
            .as_ref()
            .is_err_and(|error| error.contains("timed out") || error.contains("curl_exit=28"));
        if !timed_out {
            return result;
        }
        std::thread::sleep(remaining.min(Duration::from_secs(2)));
    }
}

/// Render an admission refusal without the CLI error envelope.
fn message(error: ToolError) -> String {
    error.into_error_data().message.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Barrier,
    };

    #[test]
    /// Two callers share one claim, and a retry can return the run once it is registered.
    fn two_batch_callers_share_the_saved_launch() {
        let state = tempfile::tempdir().unwrap();
        let calls = AtomicUsize::new(0);
        let barrier = Barrier::new(2);
        let receipt = std::thread::scope(|scope| {
            let launch = |run: &str| {
                barrier.wait();
                with_admission(
                    state.path(),
                    "pick-fixture",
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
                    |_| Ok(()),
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
        let request = json!({"state": state.path(), "card": {"admission_run_id": run}});
        assert_eq!(
            crate::native_writer_policy::decision(&request, "admission-run-id").unwrap(),
            json!(run)
        );
        let replay = || crate::native_writer_policy::decision(&request, "admission-record");
        assert_eq!(replay().unwrap(), Value::Null);
        let record = json!({"run_id": run, "status": "running", "run_kind": "native-codex"});
        let directory = pg_worker_core::run::record::run_dir(state.path(), run).unwrap();
        std::fs::write(directory.join("record.json"), record.to_string()).unwrap();
        assert_eq!(replay().unwrap(), record);
    }
}
