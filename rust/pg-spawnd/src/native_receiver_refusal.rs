//! Fence ordinary native startup replay and publish diagnostic refusals.
use super::read_record;
use pg_worker_core::{
    admission::writer_capacity_reason,
    redact::REDACTED,
    run::{lifecycle, record::run_dir, scrub::Scrubber},
};
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::OnceLock};

pub(super) const BUILD_RETRY_DIGEST: &str = "native_build_retry_sha256";
const STARTUP_DIGEST: &str = "native_startup_sha256";
const UNCONFIRMED_CPU: &str = "native capacity refusal unconfirmed: ";

/// Match a named private request to its sibling run record.
pub(super) fn canonical_receiver_request(path: &Path, request: &Path, name: &str) -> bool {
    path.file_name().is_some_and(|name| name == "record.json")
        && request.canonicalize().is_ok_and(|file| {
            path.parent()
                .and_then(|dir| dir.canonicalize().ok())
                .is_some_and(|dir| file == dir.join(name))
        })
}

/// Publish the existing typed startup result when the reservation attempt is definitive.
pub(super) fn refuse_drive_start(
    path: &Path,
    request_path: &Path,
    request: &Value,
    mut record: Value,
    reason: String,
    retry_build: bool,
) -> Result<(), String> {
    if drive_start_uncertain(&reason) || !record["pid"].is_null() {
        return Err(reason);
    }
    let disk = reason.starts_with("disk_low:");
    if crate::native_writer_cpu::reason(&reason).is_none() {
        if disk && retry_build {
            record[BUILD_RETRY_DIGEST] = build_retry_digest(request_path, request);
        }
        return refuse_start(record, path, 8, reason);
    }
    refuse_receiver(path, request_path, request, record, &reason, retry_build)
        .map_err(|error| format!("{UNCONFIRMED_CPU}{reason} ({error})"))?;
    Err(reason)
}

/// Publish the end of a run that was refused before its writer started, so that its record
/// holds no room.
pub(in crate::native_writer_host) fn refuse_start(
    record: Value,
    record_path: &Path,
    exit_code: i32,
    reason: String,
) -> Result<(), String> {
    let state = record_path
        .ancestors()
        .nth(3)
        .ok_or("record_path has no state root")?;
    let record = start_refusal(record, record_path, exit_code, reason)?;
    lifecycle::publish(state, record_path, &record).map_err(|error| error.to_string())
}

/// Build the terminal record for a writer refused before startup.
fn start_refusal(
    mut record: Value,
    record_path: &Path,
    exit_code: i32,
    reason: String,
) -> Result<Value, String> {
    // A run that already has a worktree keeps it: a later resume looks for it there.
    if !record["cwd"].is_string() {
        record["cwd"] = json!(record_path
            .parent()
            .ok_or("record directory missing")?
            .join("worktree"));
    }
    record["status"] = json!("refused");
    record["exit_code"] = json!(exit_code);
    record["error"] = json!(reason);
    record["reason"] = json!(reason);
    record["ended"] = json!(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64());
    scrub_refusal_fields(&mut record);
    Ok(record)
}

/// A cancellation or failed reservation readback gives no authority to end the current owner.
fn drive_start_uncertain(reason: &str) -> bool {
    matches!(
        reason,
        "native startup cancelled" | "writer drive reservation is no longer active"
    ) || reason.starts_with("disk_low: could not publish writer drive reservation:")
}

/// A startup snapshot has no active writer or published reservation.
fn unreserved(record: &Value) -> bool {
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
fn publish_bound_refusal(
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

/// Recognize ordinary adapter requests, including the legacy record reply.
fn needs_snapshot(record: &Value, canonical: bool) -> bool {
    !record[STARTUP_DIGEST].is_null() || (canonical && record.get("writer_places").is_some())
}

/// Permit only the build pin to change after a standalone pre-reservation disk failure.
fn build_retry_digest(path: &Path, request: &Value) -> Value {
    let mut request = request.clone();
    request
        .as_object_mut()
        .expect("native request object")
        .remove("cargo_build");
    request.sort_all_objects();
    let bound = json!([path.file_name().and_then(|name| name.to_str()), request]);
    json!(format!("{:x}", Sha256::digest(bound.to_string())))
}

/// Only a local, unowned disk refusal can carry a build retry binding.
fn permits_build_retry(saved: &Value, path: &Path, request: &Value) -> bool {
    saved["status"] == "refused"
        && saved["exit_code"] == 8
        && saved["ended"].is_number()
        && unreserved(saved)
        && saved["supervisor_pid"].is_null()
        && saved["supervisor_pid_start"].is_null()
        && saved["receiver_capacity_refused"].is_null()
        && saved["receiver_refusal_adapter"].is_null()
        && saved[STARTUP_DIGEST].is_null()
        && saved["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("disk_low:"))
        && !saved[BUILD_RETRY_DIGEST].is_null()
        && saved[BUILD_RETRY_DIGEST] == build_retry_digest(path, request)
}

/// Match the public identity of an unreserved local startup.
fn same_startup(saved: &Value, record: &Value) -> bool {
    matches!(saved["status"].as_str(), Some("queued" | "running"))
        && saved["started"].is_number()
        && saved["ended"].is_null()
        && unreserved(saved)
        && saved["receiver_capacity_refused"].is_null()
        && saved["landing_resume"] != true
        && saved["resume_number"].is_null()
        && saved["origin_receipt"] != true
        && saved["overflow_remote"] != true
        && [
            "run_id",
            "run_kind",
            "role",
            "started",
            "host",
            "item_key",
            "item_keys",
        ]
        .into_iter()
        .all(|field| saved[field] == record[field])
}

/// Require the admission snapshot and keep a published receiver refusal terminal on replay.
pub(super) fn fence_receiver_replay(
    path: &Path,
    request_path: &Path,
    request: &Value,
    digest: &str,
) -> Result<bool, String> {
    use pg_spawnd::record_file::{read_json, ReadError};
    let state = path.ancestors().nth(3).ok_or("receiver state missing")?;
    lifecycle::recover(state).map_err(|error| error.to_string())?;
    let record = &request["record"];
    let canonical = canonical_receiver_request(path, request_path, "native-request.json");
    let standalone = (canonical || canonical_receiver_request(path, request_path, "request.json"))
        && !needs_snapshot(record, canonical)
        && record.get("writer_places").is_none()
        && request["card"]["lane_admitted"] != true
        && record["supervisor_pid"].is_null()
        && record["supervisor_pid_start"].is_null()
        && unreserved(record)
        && record["run_id"]
            .as_str()
            .is_some_and(|id| run_dir(state, id).is_ok_and(|run| path == run.join("record.json")));
    match read_json(path) {
        Ok(saved) => {
            let pinned = &saved["native_request_sha256"];
            let retry = standalone && permits_build_retry(&saved, request_path, request);
            if !pinned.is_null()
                && pinned != digest
                && !(retry && request["cargo_build"].is_object())
            {
                return Err("native request changed after receiver startup was bound".into());
            }
            // The base adapter can save an unconfirmed CPU refusal without a request pin.
            // Fence that terminal result even when the replay bytes cannot be authenticated.
            if let Some(reason) = saved["reason"].as_str().filter(|reason| {
                saved["status"] == "failed"
                    && saved["ended"].is_number()
                    && unreserved(&saved)
                    && reason
                        .strip_prefix(UNCONFIRMED_CPU)
                        .and_then(crate::native_writer_cpu::reason)
                        .is_some()
            }) {
                return Err(reason.trim_end().into());
            }
            let reason = saved["reason"].as_str().filter(|reason| {
                saved["status"] == "refused"
                    && saved["ended"].is_number()
                    && unreserved(&saved)
                    && writer_capacity_reason(reason).is_some()
            });
            if !saved["receiver_capacity_refused"].is_null()
                || (pinned == digest && reason.is_some())
            {
                return Err(reason
                    .unwrap_or("native receiver already holds a terminal refusal")
                    .into());
            }
            if !record[STARTUP_DIGEST].is_null() || !saved[STARTUP_DIGEST].is_null() {
                return Err("native startup binding is unsupported".into());
            }
            Ok(retry)
        }
        Err(ReadError::Missing) if needs_snapshot(record, canonical) => {
            Err("native receiver admission has not been published".into())
        }
        Err(ReadError::Missing) => Ok(standalone),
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

/// Scrub public startup paths and diagnostics before either publication route.
fn scrub_refusal_fields(record: &mut Value) {
    // Match the adapter's assignment names and value boundary before the structural scrub.
    static ASSIGNMENT: OnceLock<Regex> = OnceLock::new();
    let assignment = ASSIGNMENT.get_or_init(|| {
        Regex::new(concat!(
            r#"(?i)(["']?\b(?:\w*_KEY|PASSWORD|PG_DSN|TOKEN|SECRET)["']?\s*[=:]\s*)"#,
            r#"("(?:\\.|[^"\\\r\n])*"|'(?:\\.|[^'\\\r\n])*'|[^\r\n]+)"#,
        ))
        .expect("receiver record assignment pattern")
    });
    let mut fields = json!({});
    for field in [
        "repo",
        "cwd",
        "writer_status_path",
        "writer_slices_path",
        "error",
        "reason",
    ] {
        if let Some(value) = record.get(field) {
            fields[field] = value.as_str().map_or(Value::Null, |text| {
                let public = assignment.replace_all(text, |matched: &regex::Captures<'_>| {
                    let value = &matched[2];
                    let quote = value.chars().next().filter(|&ch| {
                        value.len() > 1 && matches!(ch, '"' | '\'') && value.ends_with(ch)
                    });
                    if let Some(quote) = quote {
                        format!("{}{quote}{REDACTED}{quote}", &matched[1])
                    } else {
                        format!("{}{REDACTED}", &matched[1])
                    }
                });
                json!(public)
            });
        }
    }
    Scrubber::from_env(&std::env::vars_os().collect::<Vec<_>>()).scrub_record(&mut fields);
    for (field, value) in fields.as_object_mut().unwrap() {
        record[field.as_str()] = std::mem::take(value);
    }
}

/// Publish a typed CPU diagnostic against the matched startup or guarded disk retry.
fn refuse_receiver(
    path: &Path,
    request_path: &Path,
    request: &Value,
    record: Value,
    reason: &str,
    retry_build: bool,
) -> Result<(), String> {
    use pg_spawnd::record_file::{read_json, ReadError};
    let code = crate::native_writer_cpu::EXIT_CODE;
    let id = record["run_id"].as_str().ok_or("invalid receiver run ID")?;
    let state = path.ancestors().nth(3).ok_or("receiver state missing")?;
    let expected = run_dir(state, id).map_err(|error| error.to_string())?;
    if path != expected.join("record.json") {
        return Err("native receiver request does not name its saved run".into());
    }
    let canonical_request = canonical_receiver_request(path, request_path, "native-request.json");
    let saved = match read_json(path) {
        Ok(saved) => saved,
        Err(ReadError::Missing) if needs_snapshot(&record, canonical_request) => {
            return Err("native receiver admission has not been published".into());
        }
        Err(ReadError::Missing) => return refuse_start(record, path, code, reason.into()),
        Err(ReadError::Invalid) => return Err("receiver admission record unreadable".into()),
    };
    if retry_build
        && request["cargo_build"].is_object()
        && permits_build_retry(&saved, request_path, request)
    {
        let refused = start_refusal(record, path, code, reason.into())?;
        return publish_bound_refusal(state, path, &saved, &refused);
    }
    let pinned = !saved["native_request_sha256"].is_null();
    let bound = if pinned {
        record["native_request_sha256"] == saved["native_request_sha256"]
    } else {
        record["repo"] == saved["repo"]
    };
    if !same_startup(&saved, &record) || !bound || !saved[STARTUP_DIGEST].is_null() {
        return Err("receiver admission changed before capacity refusal".into());
    }
    let adapter = receiver_adapter(&saved)?;
    let mut refused = saved.clone();
    if !pinned {
        crate::records::bind_writer_paths(&mut refused, &request["card"]);
    }
    let mut refused = start_refusal(refused, path, code, reason.into())?;
    refused["receiver_refusal_adapter"] = adapter;
    // A pinned snapshot can omit cwd because the receiver created no worktree.
    if pinned && !saved["cwd"].is_string() {
        refused.as_object_mut().unwrap().remove("cwd");
    }
    refused["native_request_sha256"] = record["native_request_sha256"].clone();
    publish_bound_refusal(state, path, &saved, &refused)
}
