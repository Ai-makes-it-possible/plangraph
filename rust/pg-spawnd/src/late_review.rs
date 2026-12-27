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
    save_pending(pending, &request)?;
    request["dispatching"] = json!(true);
    save_pending(pending, &request)?;
    match command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => Ok(child.wait_with_output().ok()),
        Err(error) => {
            settle_batch(pending, None)?;
            Err(format!("cannot launch review CLI: {error}"))
        }
    }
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
    let mut result = if let Some(mut request) = read_pending(pending)? {
        require_batch_basis(&request)?;
        if let Some(reason) = request["deadline_error"].as_str() {
            return Err(reason.into());
        }
        let unbound = request["launch_ticket"].is_string();
        if unbound {
            if request["dispatching"] == false {
                discard(pending, &request)?;
                return Ok(None);
            }
            if let Err(error) = bind_launch(state, &mut request) {
                return wait_or_expire(&request, head, &error).map(Some);
            }
        }
        let record = match read_run(state, &request) {
            Ok(record) => record,
            Err(error) => {
                return wait_or_expire(&request, head, &format!("record unavailable: {error}"))
                    .map(Some);
            }
        };
        let deadline = batch_review_deadline(batch_deadline(&request)?, &record)?;
        request["expected_end"] = json!(deadline);
        if response_live(&record) {
            // A different basis cannot use this answer, but the reader still owns the attempt.
            let status = record["status"].as_str().unwrap_or("seat group pending");
            let waiting = wait_or_expire(&request, head, status)?;
            if unbound {
                save_pending(pending, &request)?;
            }
            return Ok(Some(waiting));
        }
        check_batch_completion(
            deadline,
            &record,
            request["run_id"].as_str().unwrap_or("unknown run"),
        )?;
        if request["head"] != head || &request["review_basis"] != basis {
            remove(&ready)?;
            discard(pending, &request)?;
            return Ok(None);
        }
        let mut result = match publish(state, pending, &request, &record, true) {
            Ok(Some(result)) => result,
            Ok(None) => failed(
                &request,
                record["reason"].as_str().unwrap_or("review run incomplete"),
            ),
            Err(reason) => failed(&request, &reason),
        };
        result["review_basis"] = basis.clone();
        result
    } else if let Some(result) = read_pending(&ready)? {
        require_batch_basis(&result)?;
        if result["head"] != head || &result["review_basis"] != basis {
            remove(&ready)?;
            return Ok(None);
        }
        result
    } else {
        return Ok(None);
    };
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
fn bind_launch(state: &Path, request: &mut Value) -> Result<(), String> {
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
    let seat = seats
        .next()
        .ok_or("no reader record for the saved launch ticket")?;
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
    Ok(())
}

fn batch_deadline(request: &Value) -> Result<f64, String> {
    request["expected_end"]
        .as_f64()
        .filter(|deadline| deadline.is_finite())
        .ok_or_else(|| "late review deadline missing".into())
}

/// Apply the earliest recorded seat deadline within the batch's dispatch limit.
pub(crate) fn batch_review_deadline(limit: f64, record: &Value) -> Result<f64, String> {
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
pub(crate) fn check_batch_completion(
    deadline: f64,
    record: &Value,
    run: &str,
) -> Result<(), String> {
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

/// The batch owns the dispatch deadline even if the worker leaves a live record behind.
pub(crate) fn wait_or_expire(request: &Value, head: &str, detail: &str) -> Result<Value, String> {
    if now() >= batch_deadline(request)? {
        let run = request["run_id"].as_str().unwrap_or("unknown run");
        return Err(format!("review deadline exceeded: {detail} ({run})"));
    }
    let mut result = pending_result(request);
    result["head"] = json!(head);
    Ok(result)
}

/// Report a completed attempt without a usable decision.
fn failed(request: &Value, reason: &str) -> Value {
    let mut result = json!({"status":"review_failed","head":request["head"],"run_id":request["run_id"],"reason":reason});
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

fn publish(
    state: &Path,
    pending: &Path,
    request: &Value,
    record: &Value,
    batch: bool,
) -> Result<Option<Value>, String> {
    let head = request["head"].as_str().ok_or("late review head missing")?;
    let paths = serde_json::from_value::<Vec<String>>(request["changed_paths"].clone())
        .map_err(|e| e.to_string())?;
    let mut result = if !request["group"].is_null() {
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
        crate::native_writer_host::review_record_verdict(
            state,
            record,
            head,
            &paths,
            request["expected_leg"].as_str(),
        )?
    };
    if batch {
        publish_batch_artifact(pending, head, record, &mut result)?;
    } else {
        let file = pending.with_extension("txt");
        atomic_write_private(&file, artifact_text(head, &result).as_bytes())
            .map_err(|e| e.to_string())?;
        result["path"] = json!(file);
    }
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
pub(crate) fn publish_batch_artifact(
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
            Err("batch review artifact conflicts with saved evidence".into())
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

fn finish_pending(
    state: &Path,
    pending: &Path,
    request: &Value,
    record: &Value,
    ready: Option<&Path>,
) -> Result<Option<Value>, String> {
    // Unusable evidence must not prevent a fresh run for this head.
    let result = publish(state, pending, request, record, false).unwrap_or(None);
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
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn delayed_completion_writes_the_verdict_bound_to_its_head() {
        let dir = tempfile::tempdir().unwrap();
        let pending = dir.path().join("review-abc.pending.json");
        let request = json!({"head":"abc","run_id":"run-fixture","expected_end":3600,
            "changed_paths":["src/lib.rs"]});
        save_pending(&pending, &request).unwrap();
        let mut record = json!({"run_id":"run-fixture","head_sha":"abc","host":"fixture-worker","status":"running","started":0,
            "stdout_tail":"FILES READ: src/lib.rs\nVERDICT: ACCEPT"});
        assert!(publish(dir.path(), &pending, &request, &record, false)
            .unwrap()
            .is_none());
        assert!(!pending.with_extension("txt").exists());
        record["status"] = json!("completed");
        let result = publish(dir.path(), &pending, &request, &record, false)
            .unwrap()
            .unwrap();
        assert_eq!(result["head"], "abc");
        assert_eq!(result["verdict"], "ACCEPT");
        let text = std::fs::read_to_string(result["path"].as_str().unwrap()).unwrap();
        assert!(text.contains("HEAD: abc\n"));
        assert!(text.contains("VERDICT: ACCEPT"));
    }
    #[test]
    fn finisher_retires_pending_receipt_and_keeps_completion_recoverable() {
        let dir = tempfile::tempdir().unwrap();
        let pending = dir.path().join("review-receipt.json");
        let request = json!({"head":"abc","run_id":"run-fixture","expected_end":now()+10.0,
            "changed_paths":["src/lib.rs"]});
        save_pending(&pending, &request).unwrap();
        let run = dir.path().join("runs/run-fixture/record.json");
        save_pending(
            &run,
            &json!({"run_id":"run-fixture","head_sha":"abc","host":"fixture-worker","status":"completed",
            "stdout_tail":"FILES READ: src/lib.rs\nVERDICT: ACCEPT"}),
        )
        .unwrap();
        execute(vec![
            dir.path().display().to_string(),
            pending.display().to_string(),
        ])
        .unwrap();
        assert!(pending.with_extension("txt").is_file());
        assert!(!pending.exists());
        fs::remove_file(run).unwrap();
        let result = recover(dir.path(), &pending, "abc").unwrap().unwrap();
        assert_eq!(result["run_id"], "run-fixture");
        assert_eq!(result["verdict"], "ACCEPT");
        assert!(recover(dir.path(), &pending, "abc").unwrap().is_none());
    }

    /// A batch restart reuses the same pending seat and its later exact-head decision.
    #[test]
    fn batch_review_reopens_the_same_seat_until_its_decision_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let pending = dir.path().join("review-receipt.json");
        let basis = json!({"head":"abc","observed_main":"def"});
        let request = json!({"head":"abc","run_id":"run-fixture","expected_end":now()+10.0,
            "changed_paths":["src/lib.rs"],"review_basis":basis});
        save_pending(&pending, &request).unwrap();
        let run = dir.path().join("runs/run-fixture/record.json");
        let mut record = json!({"run_id":"run-fixture","head_sha":"abc","host":"fixture-worker",
            "status":"queued","stdout_tail":"FILES READ: src/lib.rs\nVERDICT: ACCEPT"});
        save_pending(&run, &record).unwrap();
        let read = || {
            recover_batch(dir.path(), &pending, "abc", &basis)
                .unwrap()
                .unwrap()
        };
        assert_eq!(read()["status"], "review_running");
        assert_eq!(read()["run_id"], "run-fixture");
        record["status"] = json!("completed");
        save_pending(&run, &record).unwrap();
        let result = read();
        assert_eq!(result["verdict"], "ACCEPT");
        assert!(pending.exists());
        settle_batch(&pending, Some(&result)).unwrap();
        assert!(!pending.exists());
        fs::remove_file(run).unwrap();
        assert_eq!(read(), result);
    }

    #[test]
    fn batch_review_reads_only_its_attempt_and_requires_its_basis() {
        let dir = tempfile::tempdir().unwrap();
        let pending = dir.path().join("late-review-abc-step-4-attempt-2.json");
        let basis = json!({"head":"abc","base":"def"});
        let result = json!({"head":"abc","verdict":"ACCEPT","review_basis":basis});
        for name in [
            "late-review-abc.json".to_owned(),
            format!("late-review-abc-{}.json", "a".repeat(64)),
            "late-review-abc-step-4-attempt-1.json".to_owned(),
        ] {
            let old = dir.path().join(name).with_extension("ready.json");
            save_pending(&old, &result).unwrap();
        }
        let recover = || recover_batch(dir.path(), &pending, "abc", &basis);
        assert!(recover().unwrap().is_none());
        let malformed = json!({"head":"abc","run_id":"run-fixture","verdict":"ACCEPT"});
        for path in [&pending, &pending.with_extension("ready.json")] {
            save_pending(path, &malformed).unwrap();
            assert!(recover().unwrap_err().contains("review basis"));
            assert_eq!(read_pending(path).unwrap(), Some(malformed.clone()));
            remove(path).unwrap();
        }
    }

    /// An existing artifact supplies the bytes even when another staged write would fail.
    #[test]
    fn published_batch_artifact_survives_a_staging_failure() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("review.run-fixture.txt");
        let text = b"HEAD: abc\nVERDICT: ACCEPT\n";
        let fail_stage = || Err(io::Error::other("fixture staging failed"));
        assert_eq!(
            reuse_or_write_artifact(&file, text, fail_stage).unwrap_err(),
            "fixture staging failed"
        );
        reuse_or_write_artifact(&file, text, || tempfile::NamedTempFile::new_in(dir.path()))
            .unwrap();
        reuse_or_write_artifact(&file, text, fail_stage).unwrap();
        assert_eq!(fs::read(&file).unwrap(), text);
    }

    #[test]
    fn replacement_reader_keeps_the_original_acceptance_artifact() {
        let dir = tempfile::tempdir().unwrap();
        let pending = dir.path().join("late-review-abc-step-4-attempt-2.json");
        let basis = json!({"head":"abc","base":"def","diff_base":"def"});
        let completed = |id: &str, note: &str| {
            let request = json!({"head":"abc","run_id":id,"expected_end":now()+60.0,
                "changed_paths":["src/lib.rs"],"review_basis":basis});
            save_pending(&pending, &request).unwrap();
            save_pending(
                &dir.path().join("runs").join(id).join("record.json"),
                &json!({"run_id":id,"head_sha":"abc","host":"fixture-worker","status":"completed","ended":1,
                    "stdout_tail":format!("{note}\nFILES READ: src/lib.rs\nVERDICT: ACCEPT")}),
            )
            .unwrap();
            recover_batch(dir.path(), &pending, "abc", &basis)
                .unwrap()
                .unwrap()
        };
        let accepted = completed("run-original", "Original review");
        assert_eq!(accepted["verdict"], "ACCEPT");
        let path = accepted["path"].as_str().unwrap();
        let original = fs::read_to_string(path).unwrap();
        let replayed = recover_batch(dir.path(), &pending, "abc", &basis)
            .unwrap()
            .unwrap();
        assert_eq!(replayed, accepted);
        settle_batch(&pending, Some(&accepted)).unwrap();
        let refreshed = completed("run-replacement", "Replacement review");
        let replacement = refreshed["path"].as_str().unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), original);
        assert!(path.ends_with("late-review-abc-step-4-attempt-2.run-original.txt"));
        assert!(replacement.ends_with("late-review-abc-step-4-attempt-2.run-replacement.txt"));
        assert!(fs::read_to_string(replacement)
            .unwrap()
            .contains("Replacement review"));
        assert_eq!(completed("run-original", "Original review"), accepted);
        let conflict = completed("run-original", "Conflicting review text");
        assert_eq!(conflict["status"], "review_failed");
        assert_eq!(fs::read_to_string(path).unwrap(), original);
    }

    #[cfg(unix)]
    #[test]
    fn batch_restart_rejects_late_completion_when_timeout_write_fails() {
        let dir = tempfile::tempdir().unwrap();
        let reviews = dir.path().join("reviews");
        let pending = reviews.join("late-review-abc-step-4-attempt-1.json");
        let basis = json!({"head":"abc","base":"def"});
        let deadline = now() - 60.0;
        let request = json!({"head":"abc","run_id":"run-fixture","expected_end":deadline,
            "changed_paths":["src/lib.rs"],"review_basis":basis});
        save_pending(&pending, &request).unwrap();
        receipt_lock(&pending).unwrap();
        let run = dir.path().join("runs/run-fixture/record.json");
        let mut record = json!({"run_id":"run-fixture","head_sha":"abc","status":"running","host":"fixture-worker",
            "stdout_tail":"FILES READ: src/lib.rs\nVERDICT: ACCEPT"});
        save_pending(&run, &record).unwrap();

        // Occupy the receipt path so the atomic rename fails even as root.
        let original = pending.with_extension("original.json");
        fs::rename(&pending, &original).unwrap();
        fs::create_dir(&pending).unwrap();
        let write = save_pending(&pending, &json!({"deadline_error":"fixture timeout"}));
        assert!(write.is_err(), "timeout receipt unexpectedly saved");
        fs::remove_dir(&pending).unwrap();
        fs::rename(&original, &pending).unwrap();
        assert_eq!(read_pending(&pending).unwrap(), Some(request));
        let first = recover_batch(dir.path(), &pending, "abc", &basis);

        record["status"] = json!("completed");
        record["ended"] = json!(deadline + 1.0);
        save_pending(&run, &record).unwrap();
        let restarted = recover_batch(dir.path(), &pending, "abc", &basis);
        assert!(restarted.unwrap_err().contains("review deadline exceeded"));
        assert!(first.unwrap_err().contains("review deadline exceeded"));
        assert!(!pending.with_extension("run-fixture.txt").exists());

        record["ended"] = json!(deadline);
        save_pending(&run, &record).unwrap();
        let on_time = recover_batch(dir.path(), &pending, "abc", &basis)
            .unwrap()
            .unwrap();
        assert_eq!(on_time["verdict"], "ACCEPT");
    }

    #[test]
    fn failed_run_with_accept_text_retires_without_a_verdict() {
        check_retired("failed", json!(["src/lib.rs"]));
    }

    #[test]
    fn unreadable_review_retires_and_allows_retry() {
        check_retired("completed", json!("not a path list"));
    }

    fn check_retired(status: &str, paths: Value) {
        for background in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let pending = dir.path().join("review-receipt.json");
            let checkout = dir.path().join("checkout-fixture");
            fs::create_dir(&checkout).unwrap();
            save_pending(
                &pending,
                &json!({"head":"abc","run_id":"run-fixture",
                "expected_end":now()+10.0,"changed_paths":paths,"checkout":checkout}),
            )
            .unwrap();
            save_pending(
                &dir.path().join("runs/run-fixture/record.json"),
                &json!({"run_id":"run-fixture","head_sha":"abc","host":"fixture-worker","status":status,
                    "stdout_tail":"FILES READ: src/lib.rs\nVERDICT: ACCEPT"}),
            )
            .unwrap();
            if background {
                execute(vec![
                    dir.path().display().to_string(),
                    pending.display().to_string(),
                ])
                .unwrap();
            } else {
                assert!(recover(dir.path(), &pending, "abc").unwrap().is_none());
            }
            assert!(!pending.exists());
            assert!(!checkout.exists());
            assert!(!pending.with_extension("txt").exists());
            assert!(!pending.with_extension("ready.json").exists());
            assert!(recover(dir.path(), &pending, "abc").unwrap().is_none());
        }
    }

    #[test]
    fn weak_late_review_artifact_ends_with_the_validated_result() {
        let dir = tempfile::tempdir().unwrap();
        let pending = dir.path().join("review-receipt.json");
        let request = json!({"head":"abc","run_id":"run-fixture","changed_paths":["src/lib.rs"]});
        let record = json!({"run_id":"run-fixture","head_sha":"abc","host":"fixture-worker","status":"completed","stdout_tail":"VERDICT: ACCEPT"});
        let result = publish(dir.path(), &pending, &request, &record, false)
            .unwrap()
            .unwrap();
        assert_eq!(result["verdict"], "no_verdict");
        let text = fs::read_to_string(result["path"].as_str().unwrap()).unwrap();
        assert!(text.ends_with("VERDICT: NO_VERDICT\n"), "{text}");
        assert!(!text.starts_with("HEAD: abc\n"), "{text}");
    }
}

#[cfg(test)]
#[path = "late_review_group_tests.rs"]
mod group_tests;
