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
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(target_os = "linux")]
use pg_worker_core::run::chain_record::SUPERVISOR_START_FAILED as START_FAILED;
const BATCH_REGISTRATION_LIMIT: Duration = Duration::from_secs(155);
// Keep time for Keeper identity, request replay and release after the work cutoff.
const BATCH_ROLLBACK_WINDOW: Duration = Duration::from_secs(45);

/// Register under the host lock and acknowledge a requested start after supervisor handoff.
pub(super) fn register(
    state: &Path,
    request: &Value,
    args: &Args,
    admit: impl FnOnce(&Path, &Args, Instant) -> Result<Args, ToolError>,
) -> Result<Value, String> {
    if !request["record"].is_object() {
        return Err("missing or invalid launch record".into());
    }
    let wait = request
        .get("wait_seconds")
        .filter(|value| !value.is_null())
        .map(|value| {
            value
                .as_f64()
                .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
                .ok_or("timeout must be a finite nonnegative duration")
        })
        .transpose()?;
    let now = Instant::now();
    let forwarded = env::var_os(super::forward::RUN_ID).is_some()
        || env::var_os(super::forward::UNTIL).is_some();
    let remaining = if forwarded {
        let budget = env::var(super::forward::UNTIL).map_err(|_| ADMISSION_TIMEOUT)?;
        super::forward::target_remaining(&budget).ok_or(ADMISSION_TIMEOUT)?
    } else if let Some(until) = request["admission_until"].as_f64() {
        // The local Python parent supplied this timestamp on this host's clock.
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let local = (until - wall.as_secs_f64()).clamp(0.0, 180.0);
        Duration::from_secs_f64(local).saturating_sub(Duration::from_secs(15))
    } else {
        BATCH_REGISTRATION_LIMIT
    }
    .min(BATCH_REGISTRATION_LIMIT);
    let work = remaining
        .checked_sub(BATCH_ROLLBACK_WINDOW)
        .filter(|work| !work.is_zero())
        .ok_or(ADMISSION_TIMEOUT)?;
    let deadline = super::AdmissionDeadline {
        work: now + work,
        end: now + remaining,
    };
    let card = &args["card"];
    let prompt = args["prompt"].as_str().ok_or("missing launch prompt")?;
    let pick = feeder_pick::request(card, prompt)?;
    let verified = pick
        .as_ref()
        .map(|receipt| VerifiedPick::resolve(receipt, card, deadline.work))
        .transpose()?;
    let mut request = request.clone();
    #[cfg(target_os = "linux")]
    if request["start"] == true {
        if let Ok(run) = env::var(super::forward::RUN_ID) {
            if !pg_worker_core::run::record::valid_run_id(&run) {
                return Err("invalid forwarded run id".into());
            }
            request["record"]["run_id"] = json!(run);
        }
        let pid = request["starter_pid"]
            .as_u64()
            .ok_or("missing writer starter")?;
        request["record"]["registration_starter_pid"] = json!(pid);
    }
    ensure_private_dir(state).map_err(|error| error.to_string())?;
    #[cfg(target_os = "linux")]
    let _batch = crate::native_writer_host::lock_batch_launch(state, card, prompt, deadline.work)?;
    let mut response =
        match register_before(state, &request, args, admit, deadline, verified.as_ref()) {
            Ok(response) => response,
            Err(error) => unresolved_receipt(state, &request, error)?,
        };
    #[cfg(target_os = "linux")]
    if request["start"] == true && response["registration"][1] == true {
        let record = &response["registration"][0];
        let id = record["run_id"].as_str().expect("registered run");
        let directory = run_dir(state, id).expect("validated registered run");
        let path = directory.join("record.json");
        response["registration"][0] =
            match check_starter(record).and_then(|()| spawn_supervisor(&path, deadline.work)) {
                Ok(mut child) => match await_supervisor(&path, &mut child, deadline.work) {
                    Ok(owned) => owned,
                    Err(error) => abort_start(state, &path, record, &error, deadline.end, || {
                        let _ = child.kill();
                        let _ = child.wait();
                    })?,
                },
                Err(error) => abort_start(state, &path, record, &error, deadline.end, || {})?,
            };
    }
    if response["registration"][1] == false {
        if let Err(error) = retain_forwarded_replay(state, &request, &response["registration"][0]) {
            eprintln!("batch replay receipt: {error}");
        }
    }
    #[cfg(target_os = "linux")]
    if request["start"] == true {
        let record = &mut response["registration"][0];
        let handed_off = record["registration_starter_pid"].is_u64()
            && record["supervisor_pid"].is_u64()
            && !awaiting_supervisor(record);
        if handed_off && record["status"] == "running" {
            record["base_admitted"] = json!(true);
        }
        response["handed_off"] = json!(handed_off);
    }
    #[cfg(target_os = "linux")]
    drop(_batch);
    if let Some(wait) = wait.filter(|wait| !wait.is_zero()) {
        let record = &mut response["registration"][0];
        let id = record["run_id"].as_str().expect("registered run");
        *record = crate::run_owner_client::wait(state, id, true, Some(wait))
            .map_err(super::admission_message)?;
    }
    Ok(response)
}

/// If Keeper could not confirm rollback, leave a queryable run for daemon recovery.
fn unresolved_receipt(state: &Path, request: &Value, error: String) -> Result<Value, String> {
    let record = &request["record"];
    let Some(id) = record["run_id"].as_str() else {
        return Err(error);
    };
    let directory = run_dir(state, id).map_err(|_| error.clone())?;
    let pending = directory.join("pending-batch-claim.json").is_file();
    let release_unconfirmed = error.contains("; claim release failed:");
    if !pending && !release_unconfirmed {
        return Err(error);
    }
    let mut row = record.clone();
    row["status"] = json!("failed");
    row["ended"] = json!(pg_worker_core::run::finalize::now());
    row["exit_code"] = json!(6);
    row["reason"] = json!("batch claim cleanup pending");
    row["error"] = json!(error);
    scrub_record(&mut row);
    crate::records::save_initial_receipt(state, &directory, &row, Duration::ZERO)
        .map(|record| response(record, false))
        .map_err(|error| error.to_string())
}

/// Keep a lost reply to a forwarded replay addressable through the attempted run ID.
fn retain_forwarded_replay(state: &Path, request: &Value, record: &Value) -> Result<(), String> {
    if request["start"] != true || env::var_os(super::forward::RUN_ID).is_none() {
        return Ok(());
    }
    let attempt = &request["record"]["run_id"];
    let Some(id) = attempt.as_str().filter(|_| *attempt != record["run_id"]) else {
        return Ok(());
    };
    let directory = run_dir(state, id).map_err(|error| error.to_string())?;
    let now = pg_worker_core::run::finalize::now();
    let row = json!({"run_id":id,"run_kind":"native-codex","role":"implement","host":record["host"],
        "status":"completed","started":now,"ended":now,"exit_code":0,"child_run_id":record["run_id"]});
    crate::records::save_initial_receipt(state, &directory, &row, Duration::ZERO)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Register with the work cutoff and the separate claim rollback deadline.
fn register_before(
    state: &Path,
    request: &Value,
    args: &Args,
    admit: impl FnOnce(&Path, &Args, Instant) -> Result<Args, ToolError>,
    deadline: super::AdmissionDeadline,
    verified: Option<&VerifiedPick<'_>>,
) -> Result<Value, String> {
    let requested_run = &request["record"]["run_id"];
    let pick = verified.map(VerifiedPick::receipt);
    // The caller holds the batch lock until publication and supervisor handoff or rollback.
    if let Some(record) = replay(state, args, requested_run, true, pick)? {
        #[cfg(target_os = "linux")]
        {
            let same_run = record["run_id"] == *requested_run;
            if let Some(record) = registered_or_retire(state, record, deadline.end)? {
                return Ok(response(record, false));
            }
            // Retain the terminal receipt under its original identity.
            if same_run {
                return Err("abandoned launch run id already exists; use a new run id".into());
            }
        }
        #[cfg(not(target_os = "linux"))]
        return Ok(response(record, false));
    }
    let run = requested_run.as_str().ok_or("missing launch run id")?;
    let directory = run_dir(state, run).map_err(|error| error.to_string())?;
    let mut seed = request["record"].clone();
    #[cfg(target_os = "linux")]
    {
        annotate_starter(&mut seed, deadline)?;
        if !seed["supervisor_stderr_path"].is_string() {
            seed["supervisor_stderr_path"] = json!(directory.join(SUPERVISOR_LOG));
        }
    }
    let mut launch_args = args.clone();
    launch_args.insert("registration_run_id".into(), json!(run));
    launch_args.insert("registration_starter".into(), seed.clone());
    let admitted = super::admit_card(state, &launch_args, deadline, admit)?;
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
        if replay(state, args, requested_run, false, pick)?.is_some() {
            return Err("launch run id already exists".into());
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
        let mut record = seed;
        record
            .as_object_mut()
            .ok_or("missing launch record")?
            .extend(fields.as_object().expect("writer policy fields").clone());
        record["lane_admitted"] = card["lane_admitted"].clone();
        annotate_creator(&mut record, card, state, run);
        annotate_provenance(&mut record, deadline.work);
        if Instant::now() >= deadline.work {
            return Err(ADMISSION_TIMEOUT.into());
        }
        save_launch(state, &directory, request, card, record, verified)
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
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] batch: bool,
    pick: Option<&Receipt<Pick>>,
) -> Result<Option<Value>, String> {
    let card = &args["card"];
    let prompt = args["prompt"].as_str().ok_or("missing launch prompt")?;
    #[cfg(target_os = "linux")]
    if batch {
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
        || ["push_ref", "batch_id", "batch_steps", "claim_epochs"]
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

#[cfg(target_os = "linux")]
pub(crate) const ABANDONED: &str =
    "writer registration expired or its starter exited before supervisor start";

#[cfg(target_os = "linux")]
pub(crate) const SUPERVISOR_LOG: &str = "native-supervisor.stderr.log";

/// Publish the starter as owner until the native writer records its own process.
#[cfg(target_os = "linux")]
fn annotate_starter(record: &mut Value, deadline: super::AdmissionDeadline) -> Result<(), String> {
    // SAFETY: getppid reads the process's current parent without accessing memory.
    let parent = unsafe { libc::getppid() } as u32;
    let pid = record["registration_starter_pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .unwrap_or(parent);
    if pid != parent || pid <= 1 {
        return Err(ABANDONED.into());
    }
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), pid)
        .filter(|start| !pg_spawnd::unix_process::pid_gone(pid, Some(*start)))
        .ok_or(ABANDONED)?;
    record["registration_starter_pid"] = json!(pid);
    record["registration_starter_start"] = json!(start);
    record["supervisor_pid"] = json!(pid);
    record["supervisor_pid_start"] = json!(start);
    let command = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    if let Some(log) = command
        .split(|byte| *byte == 0)
        .rfind(|arg| !arg.is_empty())
        .and_then(|arg| std::str::from_utf8(arg).ok())
        .filter(|log| {
            Path::new(log).file_name().is_some_and(|name| {
                name.to_str().is_some_and(|name| {
                    name.starts_with("supervisor-") && name.ends_with(".stderr.log")
                })
            })
        })
    {
        record["supervisor_stderr_path"] = json!(log);
    }
    let monotonic = monotonic_nanos()?;
    let elapsed_clock = Instant::now();
    let work = deadline.work.saturating_duration_since(elapsed_clock);
    let work = u64::try_from(work.as_nanos()).map_err(|_| ADMISSION_TIMEOUT)?;
    record["registration_work_boot_id"] = json!(boot_id()?);
    record["registration_work_deadline_ns"] =
        json!(monotonic.checked_add(work).ok_or(ADMISSION_TIMEOUT)?);
    record["registration_deadline"] = json!(
        chrono::Utc::now().timestamp()
            + deadline
                .end
                .saturating_duration_since(elapsed_clock)
                .as_secs() as i64
    );
    Ok(())
}

/// Read the boot identity that gives the persisted monotonic cutoff its meaning.
#[cfg(target_os = "linux")]
fn boot_id() -> Result<String, String> {
    let boot =
        std::fs::read_to_string(super::forward::BOOT_ID_PATH).map_err(|_| ADMISSION_TIMEOUT)?;
    let boot = boot.trim();
    if boot.is_empty() {
        return Err(ADMISSION_TIMEOUT.into());
    }
    Ok(boot.to_owned())
}

/// Sample the Linux monotonic clock shared by the launcher and its supervisor.
#[cfg(target_os = "linux")]
fn monotonic_nanos() -> Result<u64, String> {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime writes to a valid, writable timespec.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) } != 0 {
        return Err(ADMISSION_TIMEOUT.into());
    }
    let time = Duration::new(time.tv_sec as u64, time.tv_nsec as u32);
    u64::try_from(time.as_nanos()).map_err(|_| ADMISSION_TIMEOUT.into())
}

/// Convert a same-boot cutoff back to an Instant for the journal's locked comparison.
#[cfg(target_os = "linux")]
pub(crate) fn supervisor_cutoff(record: &Value) -> Result<Instant, String> {
    let boot = boot_id()?;
    if record["registration_work_boot_id"].as_str() != Some(boot.as_str()) {
        return Err(ADMISSION_TIMEOUT.into());
    }
    let cutoff = record["registration_work_deadline_ns"]
        .as_u64()
        .ok_or(ADMISSION_TIMEOUT)?;
    // Sample in this order so conversion cannot lengthen the remaining budget.
    let now = Instant::now();
    let remaining = cutoff.saturating_sub(monotonic_nanos()?);
    now.checked_add(Duration::from_nanos(remaining))
        .ok_or_else(|| ADMISSION_TIMEOUT.into())
}

/// Whether ownership still belongs to the starter rather than a native writer.
pub(crate) fn awaiting_supervisor(record: &Value) -> bool {
    record["pid"].is_null()
        && (record["supervisor_pid"].is_null()
            || (record["registration_starter_pid"].is_u64()
                && record["supervisor_pid"] == record["registration_starter_pid"]
                && record["supervisor_pid_start"] == record["registration_starter_start"]))
}

/// Check the starter's pinned identity at each publication boundary.
#[cfg(target_os = "linux")]
pub(crate) fn check_starter(record: &Value) -> Result<(), String> {
    if let Some(pid) = record["registration_starter_pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
    {
        if pg_spawnd::unix_process::pid_gone(pid, record["registration_starter_start"].as_u64()) {
            return Err(ABANDONED.into());
        }
    }
    Ok(())
}

/// Start a detached writer before the launch cutoff.
#[cfg(target_os = "linux")]
fn spawn_supervisor(path: &Path, deadline: Instant) -> Result<std::process::Child, String> {
    use std::{
        os::unix::{fs::OpenOptionsExt, process::CommandExt},
        process::{Command, Stdio},
    };
    if Instant::now() >= deadline {
        return Err(ADMISSION_TIMEOUT.into());
    }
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
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .env_remove(super::forward::RUN_ID);
    // SAFETY: setsid is async-signal-safe and only changes the forked child.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command.spawn().map_err(|error| error.to_string())
}

/// Observe the ownership the detached writer publishes under its supervisor lock.
#[cfg(target_os = "linux")]
fn await_supervisor(
    path: &Path,
    child: &mut std::process::Child,
    deadline: Instant,
) -> Result<Value, String> {
    let child_id = child.id();
    let owned = move || {
        read_json(path)
            .ok()
            .filter(|record| record["supervisor_pid"] == child_id && !awaiting_supervisor(record))
    };
    loop {
        if let Some(record) = owned() {
            return Ok(record);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                return owned()
                    .ok_or_else(|| format!("supervisor exited before handoff ({status})"));
            }
            Ok(None) => {}
            Err(error) => return Err(error.to_string()),
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(ADMISSION_TIMEOUT.into());
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

/// Stop an unowned child even when rollback could not change the saved record.
#[cfg(target_os = "linux")]
fn abort_start(
    state: &Path,
    path: &Path,
    record: &Value,
    error: &str,
    deadline: Instant,
    stop: impl FnOnce(),
) -> Result<Value, String> {
    let mut failure = record.clone();
    failure["status"] = json!("failed");
    failure["ended"] = json!(pg_worker_core::run::finalize::now());
    failure["exit_code"] = json!(6);
    failure["reason"] = json!(format!("{START_FAILED}: {error}"));
    let mut stop = Some(stop);
    if let Err(cleanup) = abort_before(state, &failure, START_FAILED, deadline, || {
        stop.take().expect("startup stop called once")();
    }) {
        eprintln!("batch launch rollback for {}: {cleanup}", record["run_id"]);
    }
    // Publication and Keeper release can fail independently.
    if let Some(stop) = stop {
        if let Ok(owned) = read_json(path) {
            if !awaiting_supervisor(&owned) {
                return Ok(owned);
            }
        }
        stop();
    }
    read_json(path).map_err(|_| "invalid launch run record".into())
}

#[cfg(target_os = "linux")]
fn unstarted_and_abandoned(record: &Value) -> bool {
    record["status"] == "running"
        && awaiting_supervisor(record)
        && record["ended"].is_null()
        && (record["registration_deadline"]
            .as_i64()
            .or_else(|| {
                record["started"]
                    .as_f64()
                    .map(|start| start as i64 + BATCH_REGISTRATION_LIMIT.as_secs() as i64)
            })
            .is_some_and(|end| end <= chrono::Utc::now().timestamp())
            || record["registration_starter_pid"]
                .as_u64()
                .and_then(|pid| u32::try_from(pid).ok())
                .zip(record["registration_starter_start"].as_u64())
                .is_some_and(|(pid, start)| pg_spawnd::unix_process::pid_gone(pid, Some(start))))
}

/// Recheck under the supervisor lock so a late start cannot race a replacement.
#[cfg(target_os = "linux")]
fn registered_or_retire(
    state: &Path,
    record: Value,
    deadline: Instant,
) -> Result<Option<Value>, String> {
    let cleanup_pending =
        |record: &Value| record["status"] == "failed" && record["reason"] == ABANDONED;
    if !unstarted_and_abandoned(&record) && !cleanup_pending(&record) {
        return Ok(Some(record));
    }
    let run = record["run_id"].as_str().ok_or("missing launch run id")?;
    let directory = run_dir(state, run).map_err(|error| error.to_string())?;
    let path = directory.join("record.json");
    let Some(_supervisor) = crate::writer_control::try_supervisor_guard(&path)? else {
        if cleanup_pending(&record) {
            return Err(ABANDONED.into());
        }
        return Ok(Some(record));
    };
    let mut current = read_json(&path).map_err(|_| "invalid launch run record")?;
    if cleanup_pending(&current) {
        let request = read_json(&directory.join("native-request.json"))
            .map_err(|_| "invalid private launch request")?;
        release(state, run, &request["card"], ABANDONED, deadline)?;
    } else if unstarted_and_abandoned(&current) {
        current["status"] = json!("failed");
        current["reason"] = json!(ABANDONED);
        current["ended"] = json!(chrono::Utc::now().timestamp());
        current["exit_code"] = json!(6);
        abort_before(state, &current, ABANDONED, deadline, || {})?;
    } else {
        return Ok(Some(current));
    }
    Ok(None)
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
    #[cfg(target_os = "linux")]
    if let Err(error) = check_starter(&record) {
        std::fs::remove_file(&private).map_err(|error| error.to_string())?;
        return Err(error);
    }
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

/// Return the claim and stop the child only after the journal commits the abort.
#[cfg(target_os = "linux")]
fn abort_before(
    state: &Path,
    failure: &Value,
    reason: &str,
    deadline: Instant,
    stop: impl FnOnce(),
) -> Result<(), String> {
    let id = failure["run_id"].as_str().ok_or("missing failed run id")?;
    let directory = run_dir(state, id).map_err(|error| error.to_string())?;
    let path = directory.join("record.json");
    let request = {
        let _lock = crate::state::writer_admission_lock_for(
            state,
            deadline.saturating_duration_since(Instant::now()),
        )
        .map_err(|error| error.to_string())?;
        let prior = read_json(&path).map_err(|_| "invalid launch run record")?;
        if prior["run_id"] != id || failure["status"] != "failed" {
            return Err("run is not awaiting a native worker launch".into());
        }
        if prior["status"] != "running" || !awaiting_supervisor(&prior) {
            return Ok(());
        }
        let request = read_json(&directory.join("native-request.json"))
            .map_err(|_| "invalid private launch request")?;
        let mut failure = failure.clone();
        failure["error"] = failure["reason"].clone();
        scrub_record(&mut failure);
        // Handoff and abort compare the same pending record under the journal lock.
        lifecycle::publish_recovered(state, &path, &prior, &failure)
            .map_err(|error| error.to_string())?;
        let saved = read_json(&path).map_err(|_| "invalid launch run record")?;
        if saved["run_id"] != id
            || saved["status"] != "failed"
            || saved["reason"] != failure["reason"]
            || !awaiting_supervisor(&saved)
        {
            return Ok(());
        }
        request
    };
    stop();
    release(state, id, &request["card"], reason, deadline)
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
    if crate::native_writer_host::has_registered_batch_claim(card)
        && card["admission_run_id"] == run
    {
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
