//! Bind an ordinary receiver's refusal to the durable admission before returning grants.
use super::{read_record, refuse_start, start_refusal};
use pg_worker_core::{
    admission::writer_capacity_reason,
    run::{lifecycle, record::run_dir},
};
use serde_json::{json, Value};
use std::path::Path;

pub(in crate::native_writer_host) const UNCONFIRMED_CAPACITY_REFUSAL: &str =
    "native capacity refusal unconfirmed:";

/// A cancellation or failed reservation readback gives no authority to end the current owner.
pub(in crate::native_writer_host) fn drive_start_uncertain(reason: &str) -> bool {
    matches!(
        reason,
        "native startup cancelled" | "writer drive reservation is no longer active"
    ) || reason.starts_with("disk_low: could not publish writer drive reservation:")
        || reason.starts_with(UNCONFIRMED_CAPACITY_REFUSAL)
}

/// A startup snapshot has no active writer or published reservation.
pub(in crate::native_writer_host) fn unreserved(record: &Value) -> bool {
    [
        "pid",
        "pid_start",
        "session_id",
        "batch_steps_file",
        "cargo_build",
        "drive_reservation",
    ]
    .into_iter()
    .all(|field| record[field].is_null())
}

/// Publish a terminal receipt only while the admitted startup snapshot is still current.
pub(in crate::native_writer_host) fn publish_bound_refusal(
    state: &Path,
    path: &Path,
    before: &Value,
    after: &Value,
) -> Result<(), String> {
    lifecycle::publish_recovered(state, path, before, after).map_err(|error| error.to_string())?;
    if read_record(path)? != *after {
        return Err("receiver admission changed before capacity refusal".into());
    }
    Ok(())
}

/// Keep a published grant-return receipt terminal even when the same request is replayed.
pub(super) fn fence_receiver_replay(path: &Path) -> Result<(), String> {
    use pg_spawnd::record_file::{read_json, ReadError};
    let state = path.ancestors().nth(3).ok_or("receiver state missing")?;
    lifecycle::recover(state).map_err(|error| error.to_string())?;
    match read_json(path) {
        Ok(saved) if saved["receiver_capacity_refused"].is_object() => Err(saved["reason"]
            .as_str()
            .filter(|reason| {
                saved["status"] == "refused" && writer_capacity_reason(reason).is_some()
            })
            .unwrap_or("native receiver already holds a grant-return receipt")
            .into()),
        Ok(_) | Err(ReadError::Missing) => Ok(()),
        Err(ReadError::Invalid) => Err("receiver admission record unreadable".into()),
    }
}

/// Pin the detached adapter's saved supervisor stamp to our actual parent and its birth tick.
fn receiver_adapter(saved: &Value) -> Result<Value, String> {
    if saved["supervisor_pid"].is_null() && saved["supervisor_pid_start"].is_null() {
        return Ok(Value::Null);
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: getppid only reads the current process's parent ID.
        let parent = unsafe { libc::getppid() } as u32;
        if parent > 1 && saved["supervisor_pid"] == parent {
            if let Some(start) =
                pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), parent)
                    .filter(|&start| start > 0 && saved["supervisor_pid_start"] == start)
            {
                return Ok(json!({"pid":parent, "start":start}));
            }
        }
    }
    Err("receiver admission names another supervisor".into())
}

/// Bind receiver evidence to the saved run and the exact grants its admitted card supplied.
pub(super) fn refuse_receiver(
    path: &Path,
    request_path: &Path,
    card: &Value,
    record: Value,
    code: i32,
    reason: &str,
) -> Result<(), String> {
    use pg_spawnd::record_file::{read_json, ReadError};
    let id = record["run_id"].as_str().ok_or("invalid receiver run ID")?;
    let state = path.ancestors().nth(3).ok_or("receiver state missing")?;
    let expected = run_dir(state, id).map_err(|error| error.to_string())?;
    if path != expected.join("record.json") {
        return Err("native receiver request does not name its saved run".into());
    }
    let canonical_request = request_path.canonicalize().is_ok_and(|file| {
        expected
            .canonicalize()
            .is_ok_and(|dir| file == dir.join("native-request.json"))
    });
    let saved = match read_json(path) {
        Ok(saved) => saved,
        Err(ReadError::Missing) => return refuse_start(record, path, code, reason.into()),
        Err(ReadError::Invalid) => return Err("receiver admission record unreadable".into()),
    };
    let same = |fields: &[&str]| fields.iter().all(|&field| record[field] == saved[field]);
    if !matches!(saved["status"].as_str(), Some("queued" | "running"))
        || !saved["started"].is_number()
        || !saved["ended"].is_null()
        || !unreserved(&saved)
        || saved["landing_resume"] == true
        || !saved["resume_number"].is_null()
        || saved["origin_receipt"] == true
        || saved["overflow_remote"] == true
        || !same(&["run_id", "run_kind", "role", "started"])
        || !same(&["repo", "host", "item_key", "item_keys"])
    {
        return Err("receiver admission changed before capacity refusal".into());
    }
    let mut refused = start_refusal(saved.clone(), path, code, reason.into())?;
    refused["receiver_refusal_adapter"] = receiver_adapter(&saved)?;
    refused
        .as_object_mut()
        .unwrap()
        .remove("receiver_capacity_refused");
    crate::records::bind_writer_paths(&mut refused, card);
    refused["native_request_sha256"] = record["native_request_sha256"].clone();
    if canonical_request
        && saved["role"] == "implement"
        && saved["run_kind"] == "native-codex"
        && card["lane_admitted"] == true
        && card["item_keys"] == saved["item_keys"]
    {
        if let Ok(Some(epochs)) = pg_spawnd::lane_claim::supplied(card) {
            refused["receiver_capacity_refused"] = json!(epochs);
        }
    }
    publish_bound_refusal(state, path, &saved, &refused)
}
