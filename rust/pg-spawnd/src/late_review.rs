//! The native review run can finish after its caller's wait ends.
use crate::{native_review_verdict::missing_driver_tests, native_writer_host::review_group};
use pg_worker_core::{
    review_completion::{self, GRACE_SECONDS},
    run::{
        finalize::now,
        record::valid_run_id,
        record_io::{atomic_write_private, ensure_private_dir},
    },
};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, Write},
    path::Path,
    process::{Command, Output, Stdio},
    time::Duration,
};

const ARTIFACT_CONFLICT: &str = "batch review artifact conflicts with saved evidence";

pub(crate) fn live(record: &Value) -> bool {
    record["status"]
        .as_str()
        .is_some_and(review_completion::live)
}

pub(crate) fn save_pending(path: &Path, request: &Value) -> Result<(), String> {
    atomic_write_private(path, request.to_string().as_bytes()).map_err(|e| e.to_string())
}

/// Leave a durable launch ticket before invoking the batch transport.
pub(crate) fn dispatch_batch(
    command: &mut Command,
    pending: &Path,
    mut request: Value,
) -> Result<Option<Output>, String> {
    request["dispatching"] = json!(true);
    save_pending(pending, &request)?;
    let left = Duration::from_secs_f64((batch_deadline(&request)? - now()).max(0.0));
    match pg_worker_core::host_command::capture_with_environment(command.stdin(Stdio::null()), left)
    {
        Ok(output) => Ok(Some(output)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) =>
        {
            request["expected_end"] = json!(now());
            request["launch_error"] = json!(format!("cannot launch review CLI: {error}"));
            save_pending(pending, &request)?;
            Ok(None)
        }
        Err(_) => Ok(None),
    }
}

/// A pending launch keeps ownership of its head across step attempts. Its settlement
/// belongs to the attempt that consumed it, even when the ticket's filename is older.
pub(crate) fn batch_pending(
    dir: &Path,
    head: &str,
    step: usize,
    attempt: u32,
) -> Result<std::path::PathBuf, String> {
    let prefix = format!("late-review-{head}-step-{step}-attempt-");
    let current = dir.join(format!("{prefix}{attempt}.json"));
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(current),
        Err(error) => return Err(error.to_string()),
    };
    let mut previous = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        let Some(name) = name.to_str().and_then(|name| name.strip_prefix(&prefix)) else {
            continue;
        };
        let ready = name.ends_with(".ready.json");
        let ticket_attempt = name
            .strip_suffix(if ready { ".ready.json" } else { ".json" })
            .and_then(|name| name.parse::<u32>().ok());
        let Some(ticket_attempt) = ticket_attempt.filter(|ticket| *ticket <= attempt) else {
            continue;
        };
        if !ready
            || ticket_attempt == attempt
            || read_pending(&entry.path())?
                .is_some_and(|row| row["batch_review_attempt"] == attempt)
        {
            previous.push(ticket_attempt);
        }
    }
    Ok(previous
        .into_iter()
        .min()
        .map_or(current, |ticket| dir.join(format!("{prefix}{ticket}.json"))))
}

fn read_pending(path: &Path) -> Result<Option<Value>, String> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| e.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn receipt_lock(pending: &Path) -> Result<fs::File, String> {
    let dir = pending.parent().ok_or("late review directory missing")?;
    ensure_private_dir(dir).map_err(|e| e.to_string())?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(pending.with_extension("lock"))
        .map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    Ok(lock)
}

fn remove(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

/// Recover a completed review once. A test gap can be retried with the resumed writer's ticket.
pub(crate) fn recover(state: &Path, pending: &Path, head: &str) -> Result<Option<Value>, String> {
    let _lock = receipt_lock(pending)?;
    let ready = pending.with_extension("ready.json");
    if let Some(result) = read_pending(&ready)? {
        if result["head"] != head {
            return Err("late review head mismatch".into());
        }
        remove(pending)?;
        remove(&ready)?;
        return Ok((!missing_driver_tests(&result)).then_some(result));
    }
    let Some(request) = read_pending(pending)? else {
        return Ok(None);
    };
    if request["head"] != head {
        return Err("late review head mismatch".into());
    }
    let record = match read_run(state, &request) {
        Ok(record) => record,
        Err(_) => {
            discard(pending, &request)?;
            return Ok(None);
        }
    };
    if response_live(&record) {
        return Ok(Some(pending_result(&request)));
    }
    Ok(finish_pending(state, pending, &request, &record, None)?
        .filter(|result| !missing_driver_tests(result)))
}

/// Recover the current batch attempt. The caller settles it after validating its decision.
pub(crate) fn recover_batch(
    state: &Path,
    pending: &Path,
    head: &str,
    basis: &Value,
) -> Result<Option<Value>, String> {
    let _lock = receipt_lock(pending)?;
    let ready = pending.with_extension("ready.json");
    let saved_ready = read_pending(&ready)?;
    let saved_pending = match read_pending(pending) {
        Ok(saved) => saved,
        Err(_)
            if saved_ready.as_ref().is_some_and(|result| {
                result["head"] == head
                    && &result["review_basis"] == basis
                    && result["review_basis"].is_object()
            }) =>
        {
            remove(pending)?;
            None
        }
        Err(error) => return Err(error),
    };
    let ready_matches = saved_ready.as_ref().is_some_and(|result| {
        saved_pending.as_ref().is_none_or(|request| {
            result["review_basis"].is_object()
                && result["review_basis"] == request["review_basis"]
                && result["head"] == request["head"]
                && (result["run_id"] == request["run_id"] || request["launch_ticket"].is_string())
        })
    });
    if saved_ready.is_some() && !ready_matches {
        remove(&ready)?;
    }
    let saved_ready = saved_ready.filter(|_| ready_matches);
    let mut result = if let Some(result) = saved_ready {
        require_batch_basis(&result)?;
        if let Some(request) = saved_pending {
            discard(pending, &request)?;
        }
        if result["head"] != head || &result["review_basis"] != basis {
            remove(&ready)?;
            return Ok(None);
        }
        result
    } else if let Some(mut request) = saved_pending {
        require_batch_basis(&request)?;
        let unbound = request["launch_ticket"].is_string();
        if unbound {
            if request["dispatching"] == false {
                discard(pending, &request)?;
                return Ok(None);
            }
            let mut bound = request.clone();
            match bind_launch(state, &mut bound) {
                Ok(true) => {}
                Ok(false) if now() >= batch_deadline(&request)? => {
                    let reason = request["launch_error"]
                        .as_str()
                        .unwrap_or("review deadline exceeded: no reader started");
                    let mut result = failed(&request, reason);
                    result["batch_review_receipt"] = json!(pending);
                    result["batch_unstarted"] = json!(true);
                    return Ok(Some(result));
                }
                Ok(false) => {
                    let mut result = batch_wait(
                        &request,
                        head,
                        "no reader record for the saved launch ticket",
                    );
                    result["batch_unstarted"] = json!(true);
                    return Ok(Some(result));
                }
                Err(error) => return Ok(Some(batch_wait(&request, head, &error))),
            }
            request = bound;
            if let Err(error) = save_pending(pending, &request) {
                return Ok(Some(batch_wait(&request, head, &error)));
            }
        }
        let record = match read_run(state, &request) {
            Ok(record) => record,
            Err(error) => {
                return Ok(Some(batch_wait(
                    &request,
                    head,
                    &format!("record unavailable: {error}"),
                )));
            }
        };
        return batch_result(state, pending, request, &record, head, basis);
    } else {
        return Ok(None);
    };
    result["batch_review_receipt"] = json!(pending);
    Ok(Some(result))
}

/// Bind a printed dispatch response without losing the ticket if publication fails.
pub(crate) fn printed_batch(
    state: &Path,
    pending: &Path,
    binding: &Value,
    record: &Value,
    head: &str,
    basis: &Value,
) -> Result<Value, String> {
    let _lock = receipt_lock(pending)?;
    let mut request = read_pending(pending)?.ok_or("saved reader launch disappeared")?;
    request["run_id"] = binding["run_id"].clone();
    request["group"] = binding["group"].clone();
    request["launch_ticket"] = Value::Null;
    if let Err(error) = save_pending(pending, &request) {
        return Ok(batch_wait(&request, head, &error));
    }
    batch_result(state, pending, request, record, head, basis)?
        .ok_or_else(|| "printed reader used another review basis".into())
}

fn batch_result(
    state: &Path,
    pending: &Path,
    mut request: Value,
    record: &Value,
    head: &str,
    basis: &Value,
) -> Result<Option<Value>, String> {
    let saved_deadline = batch_deadline(&request)?;
    let deadline = batch_review_deadline(saved_deadline, record)?;
    if deadline != saved_deadline {
        request["expected_end"] = json!(deadline);
        if let Err(error) = save_pending(pending, &request) {
            return Ok(Some(batch_wait(&request, head, &error)));
        }
    }
    if response_live(record) {
        let status = record["status"].as_str().unwrap_or("seat group pending");
        return Ok(Some(batch_wait(&request, head, status)));
    }
    if request["head"] != head || &request["review_basis"] != basis {
        discard(pending, &request)?;
        return Ok(None);
    }
    let mut result = if let Err(reason) = check_batch_completion(
        deadline,
        record,
        request["run_id"].as_str().unwrap_or("unknown run"),
    ) {
        failed(&request, &reason)
    } else {
        let stale = batch_review_seats(record)?
            .iter()
            .filter_map(|seat| seat["reason"].as_str())
            .find(|reason| reason.starts_with("base_stale:"));
        match verdict(state, &request, record) {
            Ok(Some(result)) if !result["run_id"].as_str().is_some_and(valid_run_id) => failed(
                &request,
                stale
                    .or(result["reason"].as_str())
                    .unwrap_or("review run incomplete"),
            ),
            Ok(Some(mut result)) => {
                match publish_batch_artifact(pending, head, record, &mut result) {
                    Ok(()) => result,
                    Err(error) if error == ARTIFACT_CONFLICT => failed(&request, &error),
                    Err(error) => return Ok(Some(batch_wait(&request, head, &error))),
                }
            }
            Ok(None) => failed(
                &request,
                stale
                    .or(record["reason"].as_str())
                    .unwrap_or("review run incomplete"),
            ),
            Err(reason) => failed(&request, stale.unwrap_or(&reason)),
        }
    };
    result["review_basis"] = basis.clone();
    if request["pair"] == true {
        result["batch_review_pair"] = json!(true);
    }
    result["batch_review_receipt"] = json!(pending);
    Ok(Some(result))
}
fn require_batch_basis(receipt: &Value) -> Result<(), String> {
    receipt["review_basis"]
        .is_object()
        .then_some(())
        .ok_or_else(|| "unreadable batch review receipt: review basis missing or invalid".into())
}

/// Locate a launch by the ticket written before the dispatch command was invoked.
fn bind_launch(state: &Path, request: &mut Value) -> Result<bool, String> {
    let (ticket, head, writer) = (
        request["launch_ticket"].clone(),
        request["head"].clone(),
        request["writer_run"].clone(),
    );
    let mut seats = crate::records::run_record_paths(state)
        .filter_map(|path| crate::records::read_record_file(&path).ok())
        .filter(|record| {
            record["role"] == "review"
                && record["head_sha"] == head
                && record["native_writer_run"] == writer
                && record["native_review_ticket"] == ticket
        });
    let Some(seat) = seats.next() else {
        return Ok(false);
    };
    let id = seat["run_id"]
        .as_str()
        .filter(|id| valid_run_id(id))
        .ok_or("invalid saved reader run ID")?;
    request["run_id"] = json!(id);
    let group = if let Some(group) = seat["seat_group"].as_str() {
        let key = group
            .strip_prefix("seats-")
            .filter(|key| key.len() == 32 && key.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or("invalid saved reader seat group")?;
        let saved = crate::records::read_record_file(
            &state.join("seat-groups").join(format!("seats-{key}.json")),
        )
        .map_err(|_| "waiting for the saved reader group")?;
        let ids = saved["runs"]
            .as_array()
            .filter(|ids| ids.contains(&seat["run_id"]))
            .ok_or("saved reader group does not contain the reader")?;
        if saved["seat_group"] != group
            || seats.any(|seat| seat["seat_group"] != group || !ids.contains(&seat["run_id"]))
        {
            return Err("review ticket named unrelated seat groups".into());
        }
        json!({"seat_group":group,"pending_replacement":saved["pending_replacement"],
            "seats":ids.iter().map(|id| json!({"run_id":id})).collect::<Vec<_>>(), "replaced_run":saved["replaced_run"]})
    } else {
        if request["pair"] == true || seats.next().is_some() {
            return Err("saved review launch does not identify a unique reader".into());
        }
        review_group::attached(state, &seat)?.unwrap_or(Value::Null)
    };
    request["group"] = group;
    request["launch_ticket"] = Value::Null;
    Ok(true)
}

fn batch_deadline(request: &Value) -> Result<f64, String> {
    request["expected_end"]
        .as_f64()
        .filter(|deadline| deadline.is_finite())
        .ok_or_else(|| "late review deadline missing".into())
}

/// Apply the earliest recorded seat deadline within the batch's dispatch limit.
fn batch_review_deadline(limit: f64, record: &Value) -> Result<f64, String> {
    Ok(batch_review_seats(record)?
        .iter()
        .filter_map(|seat| seat["expected_end"].as_f64())
        .fold(limit, f64::min))
}

/// Treat a single review record as the sole seat of its attempt.
fn batch_review_seats(record: &Value) -> Result<&[Value], String> {
    if record["seat_group"].is_string() {
        review_group::seats(record)
    } else {
        Ok(std::slice::from_ref(record))
    }
}

/// A replay can decide timeliness from the original receipt and the completed reader records.
fn check_batch_completion(deadline: f64, record: &Value, run: &str) -> Result<(), String> {
    let observed = now();
    let ended_late = |seat: &Value| {
        seat["ended"]
            .as_f64()
            .map_or(observed >= deadline, |ended| ended > deadline)
    };
    if batch_review_seats(record)?.iter().any(ended_late) {
        return Err(format!("review deadline exceeded: late completion ({run})"));
    }
    Ok(())
}

/// Expiry cannot release the attempt while a seat or the launch can still be live.
fn batch_wait(request: &Value, head: &str, detail: &str) -> Value {
    let mut result = pending_result(request);
    result["head"] = json!(head);
    let reason = result["reason"].as_str().unwrap_or_default();
    result["reason"] = json!(format!("{reason}: {detail}"));
    result
}

/// Report a completed attempt without a usable decision.
fn failed(request: &Value, reason: &str) -> Value {
    let status = if reason.starts_with("base_stale:") {
        "base_stale"
    } else {
        "review_failed"
    };
    let mut result =
        json!({"status":status,"head":request["head"],"run_id":request["run_id"],"reason":reason});
    if let Some(basis) = request.get("review_basis") {
        result["review_basis"] = basis.clone();
    }
    result
}

/// Replace the pending state with a validated result, or retire an unusable attempt.
pub(crate) fn settle_batch(pending: &Path, result: Option<&Value>) -> Result<(), String> {
    let _lock = receipt_lock(pending)?;
    let ready = pending.with_extension("ready.json");
    if let Some(result) = result {
        save_pending(&ready, result)?;
    } else {
        remove(&ready)?;
    }
    if let Some(request) = read_pending(pending)? {
        discard(pending, &request)?;
    }
    Ok(())
}

fn response_live(record: &Value) -> bool {
    if record["seat_group"].is_string() {
        review_group::live(record)
    } else {
        live(record)
    }
}

fn read_run(state: &Path, request: &Value) -> Result<Value, String> {
    if !request["group"].is_null() {
        return review_group::reload(
            state,
            &request["group"],
            request["head"].as_str().ok_or("late review head missing")?,
            request["python_src"].as_str().map(Path::new),
        );
    }
    let record = crate::records::read_record(state, &request["run_id"])
        .map_err(|e| e.into_error_data().message.into_owned())?;
    if record["run_id"] != request["run_id"] {
        return Err("late review run id mismatch".into());
    }
    Ok(record)
}

pub(crate) fn pending_result(request: &Value) -> Value {
    json!({
        "status":"review_running","head":request["head"],"run_id":request["run_id"],
        "expected_end":request["expected_end"],
        "reason":format!("review_running: {} expected end {} (Unix time)",
            request["run_id"], request["expected_end"])
    })
}

fn verdict(state: &Path, request: &Value, record: &Value) -> Result<Option<Value>, String> {
    let head = request["head"].as_str().ok_or("late review head missing")?;
    let paths = serde_json::from_value::<Vec<String>>(request["changed_paths"].clone())
        .map_err(|e| e.to_string())?;
    let result = if !request["group"].is_null() {
        if response_live(record) {
            return Ok(None);
        }
        let writers = serde_json::from_value::<Vec<String>>(request["writer_families"].clone())
            .map_err(|e| e.to_string())?;
        review_group::verdict(
            state,
            record,
            head,
            &paths,
            &writers,
            request["python_src"].as_str().map(Path::new),
        )?
    } else {
        if request["run_id"] != record["run_id"] {
            return Err("late review run id mismatch".into());
        }
        if record["status"] != "completed" {
            return Ok(None);
        }
        let mut result = crate::native_writer_host::review_record_verdict(
            state,
            record,
            head,
            &paths,
            request["expected_leg"].as_str(),
        )?;
        if request["expected_leg"].is_string() {
            attach_serving_witness(record, &mut result);
        }
        result
    };
    Ok(Some(result))
}

fn artifact_text(head: &str, result: &Value) -> String {
    let text = result["text"].as_str().unwrap_or_default();
    if result["verdict"] == "no_verdict" {
        format!("{}\n\nVERDICT: NO_VERDICT\n", text.trim_end())
    } else {
        format!("HEAD: {head}\n{text}")
    }
}

/// Publish batch evidence at its step, attempt and run ID. A replay may reuse identical bytes.
fn publish_batch_artifact(
    pending: &Path,
    head: &str,
    record: &Value,
    result: &mut Value,
) -> Result<(), String> {
    let id = result["run_id"]
        .as_str()
        .filter(|id| valid_run_id(id))
        .ok_or("invalid late review result run id")?;
    let file = pending.with_extension(format!("{id}.txt"));
    let artifact = artifact_text(head, result);
    let dir = pending.parent().ok_or("late review directory missing")?;
    reuse_or_write_artifact(&file, artifact.as_bytes(), || {
        tempfile::NamedTempFile::new_in(dir)
    })?;
    result["path"] = json!(file);
    if let Ok(records) = review_group::seats(record) {
        if let Some(results) = result["seats"].as_array_mut() {
            for (row, saved) in records.iter().zip(results) {
                attach_serving_witness(row, saved);
            }
        }
        attach_serving_witness(&records[0], result);
    } else {
        attach_serving_witness(record, result);
    }
    Ok(())
}

/// Reuse a published artifact or atomically publish it if no other writer has done so.
fn reuse_or_write_artifact(
    file: &Path,
    artifact: &[u8],
    stage: impl FnOnce() -> io::Result<tempfile::NamedTempFile>,
) -> Result<(), String> {
    let verify = |saved: Vec<u8>| {
        if saved == artifact {
            Ok(())
        } else {
            Err(ARTIFACT_CONFLICT.into())
        }
    };
    match fs::read(file) {
        Ok(saved) => return verify(saved),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    let mut staged = stage().map_err(|e| e.to_string())?;
    staged
        .write_all(artifact)
        .and_then(|()| staged.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    match staged.persist_noclobber(file) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            verify(fs::read(file).map_err(|e| e.to_string())?)
        }
        Err(error) => Err(error.error.to_string()),
    }
}

/// Copy the served identity and its witness when the final attempt verifies it.
pub(crate) fn attach_serving_witness(record: &Value, result: &mut Value) {
    result["served_family"] = record["served_family"].clone();
    result["served_model"] = record["served_model"].clone();
    let witness = record["attempts"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .find(|attempt| attempt["status"] != "skipped")
        .and_then(crate::checked_run_result::serving_witness)
        .filter(|serving| {
            serving["model"] == record["served_model"]
                && serving["family"] == record["served_family"]
                && serving["kind"] == record["witness_kind"]
        });
    if let Some(witness) = witness {
        result["serving_witness"] = witness["kind"].clone();
    }
}

fn publish(
    state: &Path,
    pending: &Path,
    request: &Value,
    record: &Value,
) -> Result<Option<Value>, String> {
    if let Some(mut result) = verdict(state, request, record)? {
        let file = pending.with_extension("txt");
        let head = request["head"].as_str().ok_or("late review head missing")?;
        atomic_write_private(&file, artifact_text(head, &result).as_bytes())
            .map_err(|e| e.to_string())?;
        result["path"] = json!(file);
        Ok(Some(result))
    } else {
        Ok(None)
    }
}

fn finish_pending(
    state: &Path,
    pending: &Path,
    request: &Value,
    record: &Value,
    ready: Option<&Path>,
) -> Result<Option<Value>, String> {
    // Unusable evidence must not prevent a fresh run for this head.
    let result = publish(state, pending, request, record).unwrap_or(None);
    if let (Some(result), Some(ready)) = (&result, ready) {
        save_pending(ready, result)?;
    }
    discard(pending, request)?;
    Ok(result)
}

fn discard(pending: &Path, request: &Value) -> Result<(), String> {
    remove(pending)?;
    clean_checkout(pending, request);
    Ok(())
}

fn clean_checkout(pending: &Path, request: &Value) {
    if let Some(checkout) = request["checkout"].as_str().map(Path::new).filter(|p| {
        p.parent() == pending.parent()
            && p.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|n| n.starts_with("checkout-"))
    }) {
        let _ = fs::remove_dir_all(checkout);
    }
}

/// Start a local finisher with no inherited pipes, so the review CLI can return the receipt.
pub(crate) fn start(state: &Path, pending: &Path) -> Result<(), String> {
    review_completion::start([
        "finish-late-review".as_ref(),
        state.as_os_str(),
        pending.as_os_str(),
    ])
    .map_err(|e| e.to_string())
}

pub(crate) fn execute(args: Vec<String>) -> Result<(), String> {
    let [state, pending] = args.as_slice() else {
        return Err("finish-late-review needs a state path and pending receipt".into());
    };
    let (state, pending) = (Path::new(state), Path::new(pending));
    let Some(request) = read_pending(pending)? else {
        return Ok(());
    };
    if !request["run_id"].as_str().is_some_and(valid_run_id) {
        return Err("invalid late review run id".into());
    }
    let expected_end = request["expected_end"]
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or("late review deadline missing")?;
    loop {
        {
            let _lock = receipt_lock(pending)?;
            if read_pending(pending)?.as_ref() != Some(&request) {
                return Ok(());
            }
            let record = match read_run(state, &request) {
                Ok(record) => record,
                Err(error) => {
                    discard(pending, &request)?;
                    return Err(error);
                }
            };
            if !response_live(&record) {
                let ready = pending.with_extension("ready.json");
                return finish_pending(state, pending, &request, &record, Some(&ready)).map(|_| ());
            }
            // Allow the run record to settle after the card deadline.
            if now() >= expected_end + GRACE_SECONDS {
                remove(pending)?;
                return Err("late review did not reach terminal status".into());
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

#[cfg(test)]
#[path = "late_review_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "late_review_group_tests.rs"]
mod group_tests;
