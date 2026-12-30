//! Stop a known ready successor and verify that a retry cannot start beside it.

use super::{counter_of, session_id, session_rows, Host, ReadyProcess};
use crate::record_file::{read_json, ReadError};
use serde_json::{json, Value};
use std::path::Path;

pub(super) fn pending_job(state: &Path, role: &str, id: &str) -> Option<(String, u64)> {
    let pending = state.join("launch").join(format!("{role}.pending.json"));
    let record = read_json(&pending).ok()?;
    Some((
        saved_job(&record, id)?.to_owned(),
        record["ready_launched_ms"].as_u64()?,
    ))
}

fn saved_job<'a>(record: &'a Value, id: &str) -> Option<&'a str> {
    if record["session_id"] != id {
        return None;
    }
    record["job_id"]
        .as_str()
        .filter(|job| job.len() == 8 && job.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// Read the outgoing job while its records still belong to the predecessor.
pub(in crate::session::restart) fn outgoing_job(
    state: &Path,
    role: &str,
    id: &str,
    rows: &[Value],
) -> Result<Option<String>, String> {
    let launch = state.join("launch");
    let numbered = rows
        .iter()
        .find(|row| session_id(row) == id)
        .and_then(|row| counter_of(row, role))
        .map(|seq| launch.join(format!("sessions/{role}-{seq:04}.json")));
    let records = [
        launch.join(format!("{role}.json")),
        launch.join(format!("{role}.pending.json")),
    ];
    let mut jobs = Vec::new();
    for path in records.into_iter().chain(numbered) {
        let record = match read_json(&path) {
            Ok(record) => record,
            Err(ReadError::Missing) => continue,
            Err(ReadError::Invalid) => return Err("outgoing launch record is unreadable".into()),
        };
        if record["session_id"] == id && !record["job_id"].is_null() {
            let job =
                saved_job(&record, id).ok_or("outgoing launch record has an invalid job ID")?;
            jobs.push(job.to_ascii_lowercase());
        }
    }
    jobs.sort_unstable();
    jobs.dedup();
    if jobs.len() > 1 {
        return Err("outgoing launch records name different jobs".into());
    }
    Ok(jobs.pop())
}

/// Require a successful stop, exit of the known process and no replacement daemon worker.
pub(super) fn verify_stopped(host: &dyn Host, id: &str, job: &str) -> bool {
    let Ok(rows) = host.roster() else {
        return false;
    };
    outgoing_process(host, &rows, id, job)
        .is_some_and(|process| retire_ready(host, id, job, Some(&process)))
}

fn wait_for_exit(host: &dyn Host, id: &str, process: &ReadyProcess) -> bool {
    let deadline = host.now() + super::STOP_WAIT_S;
    loop {
        let (Ok(rows), Ok(jobs), Ok(running)) = (
            host.roster(),
            host.ready_jobs(&json!({"sessionId": id})),
            process.still_running(),
        ) else {
            return false;
        };
        if !session_rows(&rows) {
            return false;
        }
        let mut live = false;
        for row in rows.iter().filter(|row| session_id(row) == id) {
            match host.ready_process(row) {
                Ok(found) => live |= found.is_some(),
                Err(_) => return false,
            }
        }
        if !live && !running && jobs.is_empty() {
            return true;
        }
        if host.now() >= deadline {
            return false;
        }
        host.wait(1.0);
    }
}
/// Capture the bound worker under the role lock before any new launch.
pub(in crate::session::restart) fn outgoing_process(
    host: &dyn Host,
    rows: &[Value],
    id: &str,
    job: &str,
) -> Option<ReadyProcess> {
    if !session_rows(rows) {
        return None;
    }
    let mut matching = rows.iter().filter(|row| session_id(row) == id);
    let row = matching.next().filter(|_| matching.next().is_none())?;
    job_process(host, row, job)
}

fn job_process(host: &dyn Host, row: &Value, job: &str) -> Option<ReadyProcess> {
    if !host.ready_jobs(row).is_ok_and(|jobs| jobs == [job]) {
        return None;
    }
    host.ready_process(row)
        .ok()
        .flatten()
        .filter(|process| matches!(process, ReadyProcess::Verified { .. }))
}

/// Ask the recorded job to stop. A final digest requires a verified exit.
pub(in crate::session::restart) fn retire_ready(
    host: &dyn Host,
    id: &str,
    job: &str,
    process: Option<&ReadyProcess>,
) -> bool {
    request_stop(host, job) && process.is_some_and(|process| wait_for_exit(host, id, process))
}

fn request_stop(host: &dyn Host, job: &str) -> bool {
    host.run(&["claude".into(), "stop".into(), job.into()])
        .is_ok_and(|(code, _)| code == 0)
}
