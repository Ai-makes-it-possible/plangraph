//! Register a native writer on the host that will start its supervisor.
use crate::{
    errors::ToolError, native_writer_policy::decision, placement::Args,
    state::writer_admission_lock,
};
use pg_worker_core::run::{
    record::run_dir,
    record_file::{read_json, ReadError},
    record_io::{atomic_write_private, ensure_private_dir},
};
use serde_json::{json, Value};
use std::{
    env, fs, io,
    path::Path,
    time::{Duration, Instant},
};

const START_FAILED: &str = "native worker launch failed";

/// Check replay and capacity, then claim and publish the writer under the shared host lock.
pub(super) fn register(
    state: &Path,
    request: &Value,
    args: &Args,
    admit: impl FnOnce(&Path, &Args) -> Result<Args, ToolError>,
) -> Result<Value, String> {
    ensure_private_dir(state).map_err(|error| error.to_string())?;
    let _lock = writer_admission_lock(state).map_err(|error| error.to_string())?;
    if let Some(record) = replay(state, args)? {
        return Ok(response(record, false));
    }
    let mut capacity = request.clone();
    capacity["state"] = json!(state);
    let capacity = decision(&capacity, "capacity")?;
    let active = capacity[0].as_u64().ok_or("missing writer occupancy")?;
    let limit = capacity[1].as_u64().ok_or("missing writer place limit")?;
    if active >= limit {
        return Err(format!(
            "{} {active}/{limit} places occupied",
            super::NO_WRITER_PLACE
        ));
    }
    let mut policy = request.clone();
    policy["places"] = json!(limit);
    let fields = decision(&policy, "record")?;
    let mut record = request["record"].clone();
    let run = record["run_id"]
        .as_str()
        .ok_or("missing launch run id")?
        .to_owned();
    let directory = run_dir(state, &run).map_err(|error| error.to_string())?;
    match directory.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
        Ok(_) => return Err("launch run id already exists".into()),
    }
    let mut args = args.clone();
    args.insert("registration_run_id".into(), json!(run));
    record
        .as_object_mut()
        .ok_or("missing launch record")?
        .extend(fields.as_object().expect("writer policy fields").clone());
    annotate_provenance(&mut record);
    // Keeper retries have their own ten-minute bound. Allow the surrounding lane check and
    // confirmation their former launcher budget, and roll back any grant that arrives late.
    let batch = cfg!(target_os = "linux") && args["card"]["batch_steps"].is_object();
    let deadline = Instant::now() + Duration::from_secs(if batch { 660 } else { 60 });
    let admitted = super::admit_card(state, &args, true, admit)?;
    let card = &admitted["card"];
    if Instant::now() >= deadline {
        release(state, &run, card, "writer admission timed out")?;
        return Err("writer admission timed out".into());
    }
    match save_launch(&directory, request, card, record) {
        Ok(record) => Ok(response(record, true)),
        Err(error) => {
            let cleanup = fs::remove_file(directory.join("native-request.json"));
            release(state, &run, card, "writer registration did not finish")
                .map_err(|cleanup| format!("{error}; claim release failed: {cleanup}"))?;
            if let Err(cleanup) = cleanup {
                if cleanup.kind() != io::ErrorKind::NotFound {
                    return Err(format!("{error}; launch request removal failed: {cleanup}"));
                }
            }
            Err(error)
        }
    }
}

/// Preserve the lane-admit roster alongside the registered run and start decision.
fn response(record: Value, start: bool) -> Value {
    json!({
        "lane_admitted": true,
        "item_keys": record["item_keys"],
        "registration": [record, start],
    })
}

/// Return the admitted run on retry, releasing a prior claim with no published registration.
#[cfg(target_os = "linux")]
fn replay(state: &Path, args: &Args) -> Result<Option<Value>, String> {
    let card = &args["card"];
    let prompt = args["prompt"].as_str().ok_or("missing batch prompt")?;
    let Some(id) = crate::native_writer_host::saved_batch_launch(state, card, prompt)? else {
        return Ok(None);
    };
    let path = run_dir(state, &id)
        .map_err(|error| error.to_string())?
        .join("record.json");
    match read_json(&path) {
        Ok(record) if record["run_id"] == id => Ok(Some(record)),
        Err(ReadError::Missing) => {
            let keys = pg_worker_core::writer_batch_input::card_keys(card, None)?;
            let items = pg_spawnd::lane_guard::launch_keys(prompt, &keys)?;
            crate::native_writer_host::abort_batch_launch(
                state,
                &id,
                card,
                &items,
                "writer registration did not finish",
            )?;
            Ok(None)
        }
        _ => Err("invalid admission run record".into()),
    }
}

/// Native batch claims are unavailable on this platform.
#[cfg(not(target_os = "linux"))]
fn replay(_: &Path, _: &Args) -> Result<Option<Value>, String> {
    Ok(None)
}

/// Publish the private supervisor request before exposing the admitted run to inventory readers.
fn save_launch(
    directory: &Path,
    request: &Value,
    card: &Value,
    mut record: Value,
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
    if !request["cargo_build"].is_null() {
        launch["cargo_build"] = request["cargo_build"].clone();
    }
    write(&directory.join("native-request.json"), &launch)?;
    scrub_record(&mut record);
    write(&path, &record)?;
    Ok(record)
}

/// Record the Python adapter's source checkout when its module comes from a Git checkout.
fn annotate_provenance(record: &mut Value) {
    let identity = (|| {
        let source = env::split_paths(&env::var_os("PYTHONPATH")?)
            .find(|path| path.join("plangraph/spawner/overflow.py").is_file())?
            .canonicalize()
            .ok()?;
        let root = source.parent().filter(|root| root.join(".git").exists())?;
        let mut git = pg_worker_core::workspace_resolver::git_command(root);
        let output = pg_worker_core::host_command::capture(
            git.args(["rev-parse", "HEAD", "--abbrev-ref", "HEAD"]),
            Duration::from_secs(1),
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

/// Scrub the public record without changing the private launch inputs.
fn scrub_record(value: &mut Value) {
    match value {
        Value::String(text) => *text = pg_worker_core::redact::redact(text),
        Value::Array(rows) => rows.iter_mut().for_each(scrub_record),
        Value::Object(fields) => fields.iter_mut().for_each(|(key, value)| {
            if !matches!(key.as_str(), "run_id" | "host" | "item_key" | "item_keys") {
                scrub_record(value);
            }
        }),
        _ => {}
    }
}

/// Publish a failed supervisor start and return its claim even if publication fails.
pub(super) fn abort_launch(state: &Path, failure: &Value) -> Result<Value, String> {
    let id = failure["run_id"].as_str().ok_or("missing failed run id")?;
    let directory = run_dir(state, id).map_err(|error| error.to_string())?;
    let _lock = writer_admission_lock(state).map_err(|error| error.to_string())?;
    let path = directory.join("record.json");
    let prior = read_json(&path).map_err(|_| "invalid launch run record")?;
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
    scrub_record(&mut failure);
    let saved = write(&path, &failure);
    let released = release(state, id, &request["card"], START_FAILED);
    saved?;
    released?;
    Ok(failure)
}

/// Return a batch's recorded Keeper epochs on a local registration failure.
#[cfg(target_os = "linux")]
fn release(state: &Path, run: &str, card: &Value, reason: &str) -> Result<(), String> {
    if card["admission_run_id"] == run {
        let items = pg_worker_core::writer_batch_input::card_keys(card, None)?;
        crate::native_writer_host::abort_batch_launch(state, run, card, &items, reason)?;
    }
    Ok(())
}

/// Legacy native registrations have no batch epochs to return.
#[cfg(not(target_os = "linux"))]
fn release(_: &Path, _: &str, _: &Value, _: &str) -> Result<(), String> {
    Ok(())
}

/// Replace a private JSON file without exposing a partially written record.
fn write(path: &Path, value: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    atomic_write_private(path, &bytes).map_err(|error| format!("{}: {error}", path.display()))
}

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
            let record = save_launch(&directory, &input, &card, seed).unwrap();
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
}
