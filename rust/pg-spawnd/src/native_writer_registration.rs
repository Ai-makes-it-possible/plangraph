//! Register a native writer on the host that will start its supervisor.
use crate::{
    errors::ToolError,
    feeder_pick::{self, VerifiedPick},
    native_writer_policy::decision_before,
    placement::Args,
};
use pg_spawnd::lane_launch::ADMISSION_TIMEOUT;
use pg_worker_core::{
    run::{
        chain_record::{Pick, Receipt},
        lifecycle,
        record::run_dir,
        record_file::{read_json, ReadError},
        record_io::{atomic_write_private, ensure_private_dir},
    },
    workspace_resolver::is_placement_branch,
};
use serde_json::{json, Value};
use std::{
    env,
    path::Path,
    time::{Duration, Instant},
};

pub(crate) const START_FAILED: &str = pg_worker_core::run::chain_record::SUPERVISOR_START_FAILED;
const BATCH_REGISTRATION_LIMIT: Duration = Duration::from_secs(660);
// The caller waits 720 seconds. Leave time for Keeper identity, request replay and release.
const BATCH_ROLLBACK_WINDOW: Duration = Duration::from_secs(120);

/// Admit outside the host lock, then serialize capacity and publication on the admitted card.
pub(super) fn register(
    state: &Path,
    request: &Value,
    args: &Args,
    admit: impl FnOnce(&Path, &Args, Instant) -> Result<Args, ToolError>,
) -> Result<Value, String> {
    let batch = cfg!(target_os = "linux") && args["card"]["batch_steps"].is_object();
    let end = Instant::now()
        + if batch {
            BATCH_REGISTRATION_LIMIT
        } else {
            super::DIRECT_LIMIT
        };
    let deadline = super::AdmissionDeadline {
        work: if batch {
            end - BATCH_ROLLBACK_WINDOW
        } else {
            end
        },
        end,
    };
    register_before(state, request, args, admit, deadline)
}

/// Register with the work cutoff and the separate claim rollback deadline.
fn register_before(
    state: &Path,
    request: &Value,
    args: &Args,
    admit: impl FnOnce(&Path, &Args, Instant) -> Result<Args, ToolError>,
    deadline: super::AdmissionDeadline,
) -> Result<Value, String> {
    let card = &args["card"];
    let prompt = args["prompt"].as_str().ok_or("missing launch prompt")?;
    let pick = feeder_pick::request(card, prompt)?;
    let verified = pick
        .as_ref()
        .map(|receipt| VerifiedPick::resolve(receipt, card, deadline.work))
        .transpose()?;
    let batch = cfg!(target_os = "linux") && card["batch_steps"].is_object();
    if let Some(record) = replay(state, args, &request["record"]["run_id"], pick.as_ref())? {
        return Ok(response(record, false));
    }
    if batch && !crate::adapter::batch_launch_fits() {
        return Err("batch launch adapter deadline leaves no time for registration".into());
    }
    let run = request["record"]["run_id"]
        .as_str()
        .ok_or("missing launch run id")?;
    let directory = run_dir(state, run).map_err(|error| error.to_string())?;
    let mut record = request["record"].clone();
    annotate_provenance(&mut record, deadline.work);
    ensure_private_dir(state).map_err(|error| error.to_string())?;
    #[cfg(target_os = "linux")]
    let _batch = crate::native_writer_host::lock_batch_launch(state, card, prompt, deadline.work)?;
    // Callers for one batch hold its own lock from admission through publication or rollback.
    if let Some(record) = replay(state, args, &json!(run), pick.as_ref())? {
        return Ok(response(record, false));
    }
    let mut launch_args = args.clone();
    launch_args.insert("registration_run_id".into(), json!(run));
    let admitted = match super::admit_card(state, &launch_args, deadline, admit) {
        Ok(admitted) => admitted,
        Err(error) => {
            return replay(state, args, &json!(run), pick.as_ref())?
                .map_or(Err(error), |record| Ok(response(record, false)))
        }
    };
    let card = &admitted["card"];
    let saved = (|| {
        let _lock = crate::state::writer_admission_lock_for(
            state,
            deadline.work.saturating_duration_since(Instant::now()),
        )
        .map_err(|error| match error {
            pg_worker_core::lockfile::LockError::Timeout => ADMISSION_TIMEOUT.into(),
            _ => error.to_string(),
        })?;
        if let Some(record) = replay(state, args, &json!(run), pick.as_ref())? {
            return Ok(response(record, false));
        }
        if Instant::now() >= deadline.work {
            return Err(ADMISSION_TIMEOUT.into());
        }
        let items = admitted_items(card)?;
        // Close the race with other local writers without contacting Keeper again.
        pg_spawnd::lane_launch::admit_launch(&pg_spawnd::lane_launch::LaunchRequest {
            prompt: "",
            extra: &items,
            state,
        })
        .map_err(|error| error.message)?;
        let mut policy = request.clone();
        policy["state"] = json!(state);
        policy["card"] = card.clone();
        let capacity = decision_before(&policy, "capacity", Some(deadline.work))?;
        let active = capacity[0].as_u64().ok_or("missing writer occupancy")?;
        let limit = capacity[1].as_u64().ok_or("missing writer place limit")?;
        if active >= limit {
            return Err(format!(
                "{} {active}/{limit} places occupied",
                super::NO_WRITER_PLACE
            ));
        }
        policy["places"] = json!(limit);
        let fields = decision_before(&policy, "record", Some(deadline.work))?;
        record
            .as_object_mut()
            .ok_or("missing launch record")?
            .extend(fields.as_object().expect("writer policy fields").clone());
        record["lane_admitted"] = card["lane_admitted"].clone();
        annotate_creator(&mut record, card, state, run);
        if Instant::now() >= deadline.work {
            return Err(ADMISSION_TIMEOUT.into());
        }
        save_launch(state, &directory, request, card, record, verified.as_ref())
            .map(|record| response(record, true))
    })();
    if let Err(error) = &saved {
        release(
            state,
            run,
            card,
            "writer registration did not finish",
            deadline.end,
        )
        .map_err(|cleanup| format!("{error}; claim release failed: {cleanup}"))?;
    }
    saved
}

/// Preserve the lane-admit roster alongside the registered run and start decision.
fn response(record: Value, start: bool) -> Value {
    json!({
        "lane_admitted": record["lane_admitted"],
        "item_keys": record["item_keys"],
        "registration": [record, start],
    })
}

/// Identify a published launch using the pick base verified before admission locks.
fn replay(
    state: &Path,
    args: &Args,
    run: &Value,
    pick: Option<&Receipt<Pick>>,
) -> Result<Option<Value>, String> {
    let card = &args["card"];
    let prompt = args["prompt"].as_str().ok_or("missing launch prompt")?;
    #[cfg(target_os = "linux")]
    if let Some(run) = crate::native_writer_host::saved_batch_launch(state, card, prompt)? {
        let directory = run_dir(state, &run).map_err(|error| error.to_string())?;
        return match read_json(&directory.join("record.json")) {
            Ok(record) if record["run_id"] == run => {
                feeder_pick::check_replay(state, &run, pick)?;
                if pick.is_some() {
                    let saved = read_json(&directory.join("native-request.json"))
                        .map_err(|_| "missing saved pick launch request")?;
                    if !same_checkout_base(&saved["card"], card, true) {
                        return Err(
                            "pick checkout or base ref differs from the saved launch".into()
                        );
                    }
                }
                Ok(Some(record))
            }
            Err(ReadError::Missing) => Ok(None),
            _ => Err("invalid admission run record".into()),
        };
    }
    let Some(run) = run.as_str() else {
        return Ok(None);
    };
    let dir = run_dir(state, run).map_err(|error| error.to_string())?;
    let record = match read_json(&dir.join("record.json")) {
        Ok(record) if record["run_id"] == run => record,
        Err(ReadError::Missing) => return Ok(None),
        _ => return Err("invalid launch run record".into()),
    };
    let saved =
        read_json(&dir.join("native-request.json")).map_err(|_| "launch run id already exists")?;
    let keys = pg_worker_core::writer_batch_input::card_keys(card, None)?;
    let items = pg_spawnd::lane_guard::launch_keys(prompt, &keys)?;
    if saved["record"]["run_id"] != run
        || saved["prompt"] != prompt
        || saved["card"]["item_keys"] != json!(items)
        || !same_checkout_base(&saved["card"], card, pick.is_some())
        || ["push_ref", "batch_id", "batch_steps"]
            .into_iter()
            .any(|key| saved["card"][key] != card[key])
    {
        return Err("launch run id already exists".into());
    }
    feeder_pick::check_replay(state, run, pick)?;
    Ok(Some(record))
}

/// A reforwarded pick can carry a new placement ref for the same verified checkout and pin.
fn same_checkout_base(saved: &Value, card: &Value, picked: bool) -> bool {
    saved["repo"] == card["repo"]
        && (!picked || saved["batch_steps"]["base"] == card["batch_steps"]["base"])
        && (saved["base_ref"] == card["base_ref"]
            || (picked
                && [saved, card]
                    .into_iter()
                    .all(|card| card["base_ref"].as_str().is_some_and(is_placement_branch))))
}

/// Publish the private supervisor request before exposing the admitted run to inventory readers.
fn save_launch(
    state: &Path,
    directory: &Path,
    request: &Value,
    card: &Value,
    mut record: Value,
    pick: Option<&VerifiedPick<'_>>,
) -> Result<Value, String> {
    crate::records::annotate_item(&mut record, card, &mut vec![]);
    if let Some(key) = record["item_key"].as_str() {
        record["item_key"] = json!(pg_worker_core::run::record::normalize_item_key(key));
    }
    record["attempt_capture"] = json!(1);
    let effort = &record["plan"]["effort"];
    if let Some(lowered) = effort.get("lowered").filter(|value| !value.is_null()) {
        let event = json!({"event":"effort_level_lowered", "ts":record["started"],
            "item":record["item_key"].as_str().unwrap_or("adhoc"), "assigned":lowered,
            "reason":effort["reason"]});
        if record["events"].is_null() {
            record["events"] = json!([]);
        }
        if let Some(events) = record["events"].as_array_mut() {
            if !events.contains(&event) {
                events.push(event);
            }
        }
    }
    record["served_model"] = json!("unwitnessed");
    record["served_family"] = json!("unwitnessed");
    record["served_witness_reason"] =
        json!("no authenticated harness telemetry; skipped or unobserved leg");
    let path = directory.join("record.json");
    let mut launch = json!({
        "record": record,
        "card": card,
        "prompt": request["prompt"],
        "record_path": path,
    });
    if card["admission_run_id"].is_string() {
        launch["state_root"] = json!(state.canonicalize().map_err(|error| error.to_string())?);
    }
    if !request["cargo_build"].is_null() {
        launch["cargo_build"] = request["cargo_build"].clone();
    }
    let private = directory.join("native-request.json");
    feeder_pick::publish(state, card, &record, pick)?;
    write(&private, &launch)?;
    scrub_record(&mut record);
    if let Err(error) = lifecycle::publish(state, &path, &record) {
        // A failure after the journal entry was written can still finish publication.
        if lifecycle::recover(state).is_ok() && read_json(&path).is_ok_and(|saved| saved == record)
        {
            return Ok(record);
        }
        if let Err(cleanup) = std::fs::remove_file(&private) {
            return Err(format!("{error}; launch request removal failed: {cleanup}"));
        }
        return Err(format!("{}: {error}", path.display()));
    }
    Ok(record)
}

/// Record the Python adapter's source checkout when its module comes from a Git checkout.
fn annotate_provenance(record: &mut Value, deadline: Instant) {
    let identity = (|| {
        let source = env::split_paths(&env::var_os("PYTHONPATH")?)
            .find(|path| path.join("plangraph/spawner/overflow.py").is_file())?
            .canonicalize()
            .ok()?;
        let root = source.parent().filter(|root| root.join(".git").exists())?;
        let mut git = pg_worker_core::workspace_resolver::git_command(root);
        let output = pg_worker_core::host_command::capture_before(
            git.args(["rev-parse", "HEAD", "--abbrev-ref", "HEAD"]),
            Duration::from_secs(1),
            Some(deadline),
        )
        .ok()
        .filter(|output| output.status.success())?;
        let stdout = std::str::from_utf8(&output.stdout).ok()?;
        let (head, branch) = stdout.trim().split_once('\n')?;
        (matches!(head.len(), 40 | 64) && head.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| (head.to_owned(), branch.trim().to_owned()))
    })();
    if let Some((head, branch)) = identity {
        record["tree_sha"] = json!(head);
        record["tree_branch"] = json!(if branch == "HEAD" {
            "detached"
        } else {
            &branch
        });
    } else {
        record["tree_sha"] = Value::Null;
        record["tree_branch"] = Value::Null;
        record["tree_absent"] =
            json!("spawner code checkout identity unavailable at process startup");
    }
}

/// Fix the creator's notification address and the wait command in the initial receipt.
fn annotate_creator(record: &mut Value, card: &Value, state: &Path, run: &str) {
    record
        .as_object_mut()
        .expect("launch record")
        .entry("wait_cmd")
        .or_insert_with(|| json!(crate::records::wait_command(state, run)));
    if record.get("parent_role").is_some() {
        return;
    }
    let parent = [&record["parent_session"], &card["parent_session"]]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|parent| !parent.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            env::var("PLANGRAPH_SPAWN_PARENT_SESSION")
                .ok()
                .filter(|parent| !parent.is_empty())
        })
        .or_else(|| env::var("FLEET_SESSION_NAME").ok());
    if let Some(parent) = parent.filter(|parent| {
        (1..=128).contains(&parent.len())
            && parent.as_bytes()[0].is_ascii_alphanumeric()
            && parent
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    }) {
        let role = parent
            .rsplit_once('-')
            .filter(|(role, serial)| {
                !role.is_empty()
                    && serial.len() == 4
                    && serial.bytes().all(|byte| byte.is_ascii_digit())
            })
            .map_or(parent.as_str(), |(role, _)| role);
        record["parent_role"] = json!(role);
        record["parent_session"] = json!(parent);
    } else {
        record["parent_session"] = Value::Null;
        record["parent_role"] = Value::Null;
        record["parent_warning"] = json!("no parent session (no --parent-session, PLANGRAPH_SPAWN_PARENT_SESSION or FLEET_SESSION_NAME): the completion goes to the shared parent inbox only");
    }
}

/// Scrub a public run record without altering the private supervisor input.
fn scrub_record(record: &mut Value) {
    pg_worker_core::run::scrub::Scrubber::from_env(&env::vars_os().collect::<Vec<_>>())
        .scrub_record(record);
}

/// Publish a failed supervisor start and return its claim even if publication fails.
pub(super) fn abort_launch(state: &Path, failure: &Value) -> Result<Value, String> {
    let deadline = Instant::now() + super::DIRECT_LIMIT;
    let id = failure["run_id"].as_str().ok_or("missing failed run id")?;
    let directory = run_dir(state, id).map_err(|error| error.to_string())?;
    let path = directory.join("record.json");
    let (saved, request) = {
        let _lock = crate::state::writer_admission_lock_for(
            state,
            deadline.saturating_duration_since(Instant::now()),
        )
        .map_err(|error| error.to_string())?;
        let prior = read_json(&path).map_err(|_| "invalid launch run record")?;
        if prior["run_id"] == id && prior["status"] == "cancelled" {
            return Ok(prior);
        }
        if prior["run_id"] != id
            || prior["status"] != "running"
            || !prior["supervisor_pid"].is_null()
            || failure["status"] != "failed"
        {
            return Err("run is not awaiting a native worker launch".into());
        }
        let request = read_json(&directory.join("native-request.json"))
            .map_err(|_| "invalid private launch request")?;
        let mut failure = failure.clone();
        failure["error"] = failure["reason"].clone();
        scrub_record(&mut failure);
        // Compare under the journal lock so a concurrent cancellation keeps its receipt.
        (
            lifecycle::publish_recovered(state, &path, &prior, &failure),
            request,
        )
    };
    let released = release(state, id, &request["card"], START_FAILED, deadline);
    saved.map_err(|error| error.to_string())?;
    released?;
    read_json(&path).map_err(|_| "invalid launch run record".into())
}

/// Use the lane guard's ordered roster verbatim for the local fence and Keeper epoch binding.
fn admitted_items(card: &Value) -> Result<Vec<String>, String> {
    serde_json::from_value(card["item_keys"].clone()).map_err(|error| error.to_string())
}

/// Return only epochs acquired by this launch on rollback.
#[cfg(target_os = "linux")]
fn release(
    state: &Path,
    run: &str,
    card: &Value,
    reason: &str,
    deadline: Instant,
) -> Result<(), String> {
    if card["admission_run_id"] == run {
        let items = admitted_items(card)?;
        crate::native_writer_host::abort_batch_launch(state, run, card, &items, reason, deadline)?;
    }
    Ok(())
}

/// Legacy native registrations have no batch epochs to return.
#[cfg(not(target_os = "linux"))]
fn release(_: &Path, _: &str, _: &Value, _: &str, _: Instant) -> Result<(), String> {
    Ok(())
}

/// Replace a private JSON file without exposing a partially written record.
fn write(path: &Path, value: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    atomic_write_private(path, &bytes).map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(all(test, target_os = "linux"))]
#[path = "native_writer_registration_timeout_test.rs"]
mod timeout_test;

#[cfg(test)]
mod tests {
    use super::*;

    /// The launch request and initial run agree on the admitted identity and complete roster.
    #[test]
    fn launch_request_uses_the_admitted_run_and_roster() {
        let state = tempfile::tempdir().unwrap();
        for card in [
            json!({"admission_run_id":"run-claimed", "item_keys":["demo:ONE", "demo:TWO"]}),
            json!({"item_keys":["demo:LEGACY"]}),
        ] {
            let run = card["admission_run_id"].as_str().unwrap_or("run-legacy");
            let directory = run_dir(state.path(), run).unwrap();
            let input = json!({"prompt":"work", "cargo_build":{"target":"fixture"}});
            let seed = json!({"run_id":run, "item_keys":["demo:OLD"], "status":"running"});
            let record = save_launch(state.path(), &directory, &input, &card, seed, None).unwrap();
            assert_eq!(record["run_id"], run);
            assert_eq!(record["item_keys"], card["item_keys"]);
            let path = directory.join("record.json");
            assert_eq!(read_json(&path).unwrap(), record);
            let saved = read_json(&directory.join("native-request.json")).unwrap();
            assert_eq!(saved["record"], record);
            assert_eq!(saved["record_path"], json!(path));
            assert_eq!(saved["card"], card);
            for key in ["prompt", "cargo_build"] {
                assert_eq!(saved[key], input[key]);
            }
        }
    }
    /// The public record keeps the supervisor's identity fields while masking planted credentials.
    #[test]
    fn registration_keeps_structural_fields_and_masks_secrets() {
        let state = tempfile::tempdir().unwrap();
        let directory = run_dir(state.path(), "run-fixture").unwrap();
        let reference = "refs/heads/codex/batch-spawner-admission-2";
        let path = "/tmp/example/source/checkouts/native/writer/registration/fixture";
        let token = "fixture-value";
        let seed = json!({"run_id":"run-fixture","status":"running","base_ref":reference,
            "branch":reference,"repo":path,"tool_path":format!("{path}/bin:/usr/bin"),
            "PATH":format!("{path}/bin:/usr/bin"),"tree_sha":"7".repeat(40),"head":"8".repeat(40),
            "cwd":path,"nested":{"api_token":token}});
        let card = json!({"item_keys":["demo:ONE"]});
        let record = save_launch(
            state.path(),
            &directory,
            &json!({"prompt":"work"}),
            &card,
            seed.clone(),
            None,
        )
        .unwrap();
        for field in [
            "base_ref",
            "branch",
            "repo",
            "tool_path",
            "PATH",
            "tree_sha",
            "head",
            "cwd",
        ] {
            assert_eq!(record[field], seed[field], "{field}");
        }
        assert!(!record.to_string().contains(token));
        assert_eq!(record["nested"]["api_token"], "[REDACTED]");
        assert_eq!(read_json(&directory.join("record.json")).unwrap(), record);
    }
}
