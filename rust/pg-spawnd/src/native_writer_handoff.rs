//! Transfer published ownership and fence a failed launch before returning its grants.
use super::{
    awaiting_supervisor, check_starter, check_supervisor_cutoff_with, monotonic_nanos,
    scrub_record, write, ABANDONED, SUPERVISOR_LOG,
};
use pg_spawnd::lane_launch::ADMISSION_TIMEOUT;
use pg_worker_core::run::{
    chain_record::{Pick, Receipt, SUPERVISOR_START_FAILED as START_FAILED},
    lifecycle,
    record_file::{read_json, ReadError},
};
use serde_json::{json, Value};
use std::{
    env,
    fs::File,
    io::{self, Read},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::Path,
    time::Instant,
};

pub(crate) const START_RELEASE: u8 = 1;
pub(crate) const START_READY: u8 = 2;
const START_FENCE: &str = "failed-start.json";

/// Open both ends of a local channel accessed through inherited file descriptors.
pub(super) fn handoff_channel() -> io::Result<(File, File)> {
    let (launcher, supervisor) = UnixStream::pair()?;
    Ok((
        File::from(OwnedFd::from(launcher)),
        File::from(OwnedFd::from(supervisor)),
    ))
}

/// Start a detached supervisor with both handoff bytes on one channel inherited as stdin.
pub(super) fn spawn_supervisor(
    path: &Path,
    check: impl FnOnce() -> Result<(), String>,
) -> Result<(std::process::Child, File), String> {
    use std::{
        os::unix::{fs::OpenOptionsExt, process::CommandExt},
        process::{Command, Stdio},
    };
    let (launcher, supervisor) = handoff_channel().map_err(|error| error.to_string())?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path.with_file_name(SUPERVISOR_LOG))
        .map_err(|error| error.to_string())?;
    let mut command = Command::new(env::current_exe().map_err(|error| error.to_string())?);
    command
        .arg("native-writer")
        .arg(path.with_file_name("native-request.json"))
        .stdin(Stdio::from(supervisor))
        .stdout(Stdio::null())
        .stderr(log);
    // SAFETY: setsid is async-signal-safe and only changes the forked child.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    check()?;
    let child = command.spawn().map_err(|error| error.to_string())?;
    Ok((child, launcher))
}

/// Confirm journal publication on the same channel that authorizes the supervisor to run.
pub(super) fn handoff(
    state: &Path,
    path: &Path,
    record: &Value,
    deadline: crate::lane_admit::AdmissionDeadline,
    pick: Option<&Receipt<Pick>>,
    spawn: impl FnOnce() -> Result<(std::process::Child, File), String>,
) -> (Value, bool) {
    let (mut child, mut gate) = match check_starter(record).and_then(|()| spawn()) {
        Ok(child) => child,
        Err(error) => {
            return (
                abort_start(state, path, record, &error, deadline.end, || {}),
                false,
            )
        }
    };
    let child_start =
        pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), child.id());
    let result = await_publication(&mut gate, deadline.work).and_then(|()| {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            return Err(format!("supervisor exited before handoff ({status})"));
        }
        let owned = read_json(path).map_err(|_| "invalid supervisor record")?;
        if owned["run_id"] != record["run_id"]
            || owned["status"] != "running"
            || !owned["ended"].is_null()
            || owned["supervisor_pid"] != child.id()
            || awaiting_supervisor(&owned)
        {
            return Err("writer ownership changed before handoff".into());
        }
        check_starter(record)?;
        if let Some(pick) = pick {
            crate::feeder_pick::check_start(pick)?;
        }
        release_supervisor(&mut gate, record, monotonic_nanos)?;
        Ok(owned)
    });
    drop(gate);
    match result {
        Ok(mut owned) => {
            // Registration still holds the batch lock, so replay cannot precede this receipt.
            match lifecycle::publish_native_handoff_release(state, path, &owned) {
                Ok(()) => owned["supervisor_started"] = json!(true),
                Err(error) => eprintln!("batch handoff for {}: {error}", owned["run_id"]),
            }
            (owned, true)
        }
        Err(error) => {
            let mut prior = record.clone();
            prior["supervisor_pid"] = json!(child.id());
            prior["supervisor_pid_start"] = json!(child_start);
            let failed = abort_start(state, path, &prior, &error, deadline.end, || {
                let _ = child.kill();
                let _ = child.try_wait();
            });
            (failed, false)
        }
    }
}

/// A replay can use the release receipt or an older record already bound to the batch runner.
pub(super) fn acknowledged_handoff(path: &Path, record: &Value) -> bool {
    record["status"] == "running"
        && (lifecycle::native_supervisor_started(record)
            || lifecycle::native_handoff_released(path))
}

/// Check the cutoff immediately before writing the release byte.
pub(super) fn release_supervisor(
    gate: &mut impl std::io::Write,
    record: &Value,
    now: impl FnOnce() -> Result<u64, String>,
) -> Result<(), String> {
    check_supervisor_cutoff_with(record, now)?;
    gate.write_all(&[START_RELEASE])
        .map_err(|error| error.to_string())
}

/// Wait only to the work cutoff for a byte sent after the journal watermark is durable.
pub(super) fn await_publication(gate: &mut File, deadline: Instant) -> Result<(), String> {
    let mut signal = libc::pollfd {
        fd: gate.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(ADMISSION_TIMEOUT.into());
        }
        let millis = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
        // SAFETY: signal is one initialized poll descriptor and gate owns its open FD.
        match unsafe { libc::poll(&mut signal, 1, millis) } {
            0 => continue,
            -1 => {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error.to_string());
                }
            }
            _ => break,
        }
    }
    let mut byte = [0];
    if gate.read_exact(&mut byte).is_ok() && byte == [START_READY] {
        Ok(())
    } else {
        Err("supervisor exited before confirming ownership publication".into())
    }
}

/// Fence a failed handoff and return its claim before attempting to reap the child.
pub(super) fn abort_start(
    state: &Path,
    path: &Path,
    prior: &Value,
    error: &str,
    deadline: Instant,
    reap: impl FnOnce(),
) -> Value {
    let reason = format!("{START_FAILED}: {error}");
    let fence = |current: &Value| {
        if failed_owner(current, prior) {
            save_start_marker(path, START_FENCE, &json!(reason))?;
        }
        Ok(())
    };
    // A direct takeover also holds the batch lock. If the stopped child owns the
    // journal, the batch lock still serializes this check and fence against takeover.
    let current = lifecycle::try_inspect(state, path, fence).or_else(|_| {
        let current = read_json(path).map_err(|_| io::Error::other("invalid launch run record"))?;
        fence(&current)?;
        Ok::<_, io::Error>(current)
    });
    let outcome = match current {
        Ok(current) if failed_owner(&current, prior) => {
            finish_failed_start(state, path, &current, &reason, deadline).0
        }
        Ok(current) => {
            if owns_unreleased_start(&current, prior) {
                if let Err(error) = return_start_claim(state, &current, &reason, deadline) {
                    eprintln!("batch launch rollback for {}: {error}", current["run_id"]);
                }
            }
            current
        }
        Err(error) => {
            eprintln!("batch start fence for {}: {error}", prior["run_id"]);
            failed_record(prior, &reason)
        }
    };
    reap();
    outcome
}

/// Accept only the original starter or its unreleased child as the failed owner.
fn failed_owner(current: &Value, prior: &Value) -> bool {
    (current["status"] == "running" || current["reason"] == ABANDONED)
        && owns_unreleased_start(current, prior)
}

/// Match a pre-release owner even if cancellation already made its run terminal.
fn owns_unreleased_start(current: &Value, prior: &Value) -> bool {
    !lifecycle::native_supervisor_started(current)
        && current["run_id"] == prior["run_id"]
        && current["registration_starter_pid"] == prior["registration_starter_pid"]
        && current["registration_starter_start"] == prior["registration_starter_start"]
        && (awaiting_supervisor(current)
            || (current["pid"].is_null()
                && current["supervisor_pid"] == prior["supervisor_pid"]
                && current["supervisor_pid_start"] == prior["supervisor_pid_start"]))
}

/// Make the private start fence durable before allowing registration to return.
fn save_start_marker(path: &Path, name: &str, value: &Value) -> io::Result<()> {
    write(&path.with_file_name(name), value).map_err(io::Error::other)?;
    File::open(
        path.parent()
            .ok_or_else(|| io::Error::other("missing run directory"))?,
    )?
    .sync_all()
}

/// Fence this run before returning its claim and leave a receipt even if publication stalls.
pub(crate) fn fail_supervisor_start(
    state: &Path,
    path: &Path,
    prior: &Value,
    reason: &str,
    deadline: Instant,
) -> (Value, bool) {
    if let Err(error) = save_start_marker(path, START_FENCE, &json!(reason)) {
        eprintln!("batch start fence for {}: {error}", prior["run_id"]);
        return (failed_record(prior, reason), false);
    }
    finish_failed_start(state, path, prior, reason, deadline)
}

/// Retry the fenced epoch return before attempting to publish the failure.
pub(super) fn finish_failed_start(
    state: &Path,
    path: &Path,
    prior: &Value,
    reason: &str,
    deadline: Instant,
) -> (Value, bool) {
    let released = return_start_claim(state, prior, reason, deadline)
        .map_err(|error| {
            eprintln!("batch launch rollback for {}: {error}", prior["run_id"]);
        })
        .is_ok();
    (settled_start_failure(state, path, prior, reason), released)
}

/// Read the local fence that prevents a stopped launch from resuming on a stale projection.
pub(crate) fn start_failure(path: &Path) -> Result<Option<String>, String> {
    match read_json(&path.with_file_name(START_FENCE)) {
        Ok(value) => value
            .as_str()
            .map(|reason| Some(reason.to_owned()))
            .ok_or_else(|| "invalid failed start fence".into()),
        Err(ReadError::Missing) => Ok(None),
        Err(ReadError::Invalid) => Err("invalid failed start fence".into()),
    }
}

/// Retire the fence once the journal and the released admission carry the outcome.
pub(crate) fn clear_start_failure(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path.with_file_name(START_FENCE)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Use the same run identity for a failure response while its journal publication is pending.
fn settled_start_failure(state: &Path, path: &Path, prior: &Value, reason: &str) -> Value {
    match lifecycle::try_update(state, path, |current| Ok(failure_update(current, reason))) {
        Ok(saved) if saved["status"] != "running" => return saved,
        Ok(_) => {}
        Err(error) => eprintln!("batch start publication for {}: {error}", prior["run_id"]),
    }
    failed_record(prior, reason)
}

/// Recover an interrupted publication before settling the stopped supervisor's record.
pub(crate) fn settle_failed_start(
    state: &Path,
    path: &Path,
    reason: &str,
) -> Result<Value, String> {
    lifecycle::recover(state).map_err(|error| error.to_string())?;
    let prior = read_json(path).map_err(|_| "invalid launch run record")?;
    give_back_supervisor(state, path, &prior, reason)
}

/// Mark an unreleased handoff as ended and return its ownership to the starter.
pub(crate) fn give_back_supervisor(
    state: &Path,
    path: &Path,
    prior: &Value,
    reason: &str,
) -> Result<Value, String> {
    let Some(failure) = failure_update(prior, reason) else {
        return Ok(prior.clone());
    };
    lifecycle::publish_recovered(state, path, prior, &failure)
        .map_err(|error| error.to_string())?;
    read_json(path).map_err(|_| "invalid launch run record".into())
}

/// Keep terminal outcomes and replace only an active start or its abandonment projection.
fn failure_update(prior: &Value, reason: &str) -> Option<Value> {
    (prior["status"] == "running" || (prior["reason"] == ABANDONED && prior["reason"] != reason))
        .then(|| failed_record(prior, reason))
}

/// Build the terminal receipt of a supervisor that never entered the runner.
pub(crate) fn failed_record(prior: &Value, reason: &str) -> Value {
    let mut failure = prior.clone();
    let capacity = crate::native_writer_cpu::reason(reason).is_some();
    failure["status"] = json!(if capacity { "refused" } else { "failed" });
    failure["ended"] = json!(pg_worker_core::run::finalize::now());
    failure["exit_code"] = json!(if capacity {
        crate::native_writer_cpu::BATCH_EXIT_CODE
    } else {
        6
    });
    failure["reason"] = json!(reason);
    failure["error"] = failure["reason"].clone();
    failure["supervisor_pid"] = failure["registration_starter_pid"].clone();
    failure["supervisor_pid_start"] = failure["registration_starter_start"].clone();
    scrub_record(&mut failure);
    failure
}

/// Return the claim after the saved outcome has fenced off supervisor takeover.
fn return_start_claim(
    state: &Path,
    record: &Value,
    reason: &str,
    deadline: Instant,
) -> Result<(), String> {
    let id = record["run_id"].as_str().ok_or("missing failed run id")?;
    crate::native_writer_host::abort_failed_start(state, id, reason, deadline)
}
