//! Bind the binary's batch command to an admitted native run under its supervisor lock.
use super::{
    batch_services::Services,
    batch_steps_actions::{record_outcome, Actions},
    commands, output, Driver, Host,
};
use crate::feeder_pick;
use pg_spawnd::batch_steps_cli::{self, Admitted, Args};
use pg_worker_core::run::{
    chain_record::{self, Admission, Pick, Receipt, Step},
    record::{run_dir, valid_run_id},
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) fn execute(argv: &[String], out: &mut dyn Write) -> Result<(), String> {
    report_exit(dispatch(argv, out))
}

/// Dispatch a batch while preserving the outcome for its registered supervisor.
fn dispatch(argv: &[String], out: &mut dyn Write) -> Result<i32, batch_steps_cli::Refusal> {
    pg_worker_core::priority::enter(pg_worker_core::priority::Class::AGENT);
    batch_steps_cli::dispatch_native(
        argv,
        crate::round_progress::MAX_ROUNDS,
        admit,
        out,
        &mut || chrono::Utc::now().timestamp_millis(),
    )
}

/// Preserve the command's exit status and error output.
fn report_exit(result: Result<i32, batch_steps_cli::Refusal>) -> Result<(), String> {
    match result {
        Ok(0) => Ok(()),
        Ok(code) => std::process::exit(code),
        Err(error) if error.exit_code() == 2 => Err(error.to_string()),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(error.exit_code())
        }
    }
}

/// Hand the placed launcher registration to the existing step runner.
pub(crate) fn start_registered(request: &Value, path: &Path) -> Result<(), String> {
    use std::os::fd::AsFd;
    let state = pg_spawnd::state::resolve_state(request["state_root"].as_str(), |key| {
        std::env::var_os(key)
    })?;
    let path = path.canonicalize().map_err(|error| error.to_string())?;
    let (state, directory, _) = configured_run(&state, &path)?;
    if !matches_record_path(request, &directory.join("record.json")) {
        return Err("registration record is outside the configured native run directory".into());
    }
    let record_path = directory.join("record.json");
    let mut gate = (request["start"] == true)
        .then(|| {
            std::io::stdin()
                .as_fd()
                .try_clone_to_owned()
                .map(File::from)
        })
        .transpose()
        .map_err(|error| error.to_string())?;
    take_supervisor(&state, &record_path, gate.as_mut())?;
    drop(gate);
    let result = registered_steps(request, &path, &state, directory);
    if let Err(error) = &result {
        // A launch error before the runner takes over still belongs to the returned run.
        let code = if crate::native_writer_cpu::reason(error).is_some() {
            crate::native_writer_cpu::BATCH_EXIT_CODE
        } else {
            6
        };
        if let Ok(_owner) = crate::writer_control::supervisor_guard(&record_path) {
            let current = commands::read_record(&record_path)?;
            if current["status"] == "running" && current["ended"].is_null() {
                commands::refuse_start(current, &record_path, code, error.clone())?;
            }
        }
    } else {
        refill_writer_host();
    }
    result
}

/// Give an active feeder timer an immediate turn after a writer completes.
fn refill_writer_host() {
    use std::{process::Stdio, time::Duration};
    let systemctl = |args: &[&str]| {
        let mut command = Command::new("systemctl");
        command.arg("--user").args(args).stdin(Stdio::null());
        pg_worker_core::host_command::capture_with_environment(&mut command, Duration::from_secs(5))
            .is_ok_and(|output| output.status.success())
    };
    if systemctl(&["is-active", "--quiet", "pg-feeder.timer"])
        && !systemctl(&["start", "--no-block", "pg-feeder.service"])
    {
        eprintln!("native writer finished but the feeder could not be started");
    }
}

/// Publish ownership under the supervisor lock and keep it until the launcher decides.
pub(crate) fn take_supervisor(
    state: &Path,
    path: &Path,
    gate: Option<&mut File>,
) -> Result<(), String> {
    take_supervisor_with(state, path, gate, || Ok(()))
}

/// Publish the pinned owner and wait for the launcher, or recheck the explicit start cutoff.
pub(crate) fn take_supervisor_with(
    state: &Path,
    path: &Path,
    gate: Option<&mut File>,
    before_append: impl FnOnce() -> std::io::Result<()>,
) -> Result<(), String> {
    let _owner = crate::writer_control::supervisor_guard(path)?;
    check_start_fence(path)?;
    let record = commands::read_record(path)?;
    if record["registration_starter_pid"].is_null() {
        if gate.is_some() {
            return Err("writer has no registration starter".into());
        }
        return Ok(());
    }
    if record["status"] != "running" {
        return Err(record["reason"]
            .as_str()
            .unwrap_or("writer is no longer running")
            .to_owned());
    }
    if !crate::lane_admit::awaiting_supervisor(&record) {
        return Err("writer already has a supervisor".into());
    }
    let cutoff = gate
        .is_none()
        .then(|| crate::lane_admit::supervisor_work_deadline(&record))
        .transpose()?;
    let pick = if gate.is_none() {
        let run = record["run_id"].as_str().ok_or("missing writer run ID")?;
        chain_record::read::<Pick>(state, run).map_err(|error| error.to_string())?
    } else {
        None
    };
    let mut owned = record.clone();
    pin_supervisor(&mut owned)?;
    owned["supervisor_stderr_path"] = json!(path.with_file_name(crate::lane_admit::SUPERVISOR_LOG));
    let mut matched = false;
    let publication = pg_worker_core::run::lifecycle::publish_recovered_checked(
        state,
        path,
        &record,
        &owned,
        cutoff,
        || {
            matched = true;
            // Registration without a requested start supports the explicit native-writer command.
            if gate.is_none() {
                crate::lane_admit::check_supervisor_cutoff(&record)
                    .map_err(std::io::Error::other)?;
                if let Some(pick) = &pick {
                    feeder_pick::check_start(pick).map_err(std::io::Error::other)?;
                }
            }
            before_append()
        },
    );
    let decision = publication
        .map_err(|error| error.to_string())
        .and_then(|()| {
            // The journal skips the callback and the write when another outcome has already won.
            if matched {
                Ok(())
            } else {
                Err("writer no longer awaits its supervisor".into())
            }
        });
    if gate.is_none() {
        let still_in_time = crate::lane_admit::check_supervisor_cutoff(&record);
        let rollback = matched || still_in_time.is_err();
        if let Err(error) = still_in_time.and(decision) {
            if rollback {
                let current = commands::read_record(path)?;
                if current == record || current == owned {
                    crate::lane_admit::fail_supervisor_start(
                        state,
                        path,
                        &current,
                        &error,
                        crate::lane_admit::supervisor_rollback_deadline(&record),
                    );
                }
            }
            return Err(error);
        }
        publish_supervisor_start(state, path);
        return Ok(());
    }
    decision?;
    if let Some(gate) = gate {
        let mut byte = [0];
        if gate.write_all(&[crate::lane_admit::START_READY]).is_err()
            || gate.read_exact(&mut byte).is_err()
            || byte != [crate::lane_admit::START_RELEASE]
        {
            crate::lane_admit::give_back_supervisor(
                state,
                path,
                &owned,
                crate::lane_admit::ABANDONED,
            )?;
            return Err(crate::lane_admit::ABANDONED.into());
        }
    }
    publish_supervisor_start(state, path);
    Ok(())
}

#[cfg(test)]
thread_local! {
    static FAIL_START_PUBLICATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Simulate one start publication write failure in this test's supervisor thread.
#[cfg(test)]
pub(crate) fn fail_next_start_publication() {
    FAIL_START_PUBLICATION.set(true);
}

/// Publish the released supervisor without waiting for the journal or stopping the runner.
pub(super) fn publish_supervisor_start(state: &Path, path: &Path) -> bool {
    match pg_worker_core::run::lifecycle::try_update(state, path, |current| {
        if current["supervisor_pid"] != std::process::id() || current["status"] != "running" {
            return Err(std::io::Error::other("supervisor no longer owns the run"));
        }
        if current["supervisor_started"] == true {
            return Ok(None);
        }
        #[cfg(test)]
        if FAIL_START_PUBLICATION.take() {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        let mut started = current.clone();
        started["supervisor_started"] = json!(true);
        Ok(Some(started))
    }) {
        Ok(_) => true,
        Err(error) => {
            eprintln!(
                "batch supervisor start publication for {}: {error}",
                path.display()
            );
            false
        }
    }
}

/// Refuse a launch that has been fenced even while its projection still shows a live starter.
fn check_start_fence(path: &Path) -> Result<(), String> {
    match crate::lane_admit::start_failure(path)? {
        Some(reason) => Err(reason),
        None => Ok(()),
    }
}

/// Pin ownership to this process and its Linux start tick.
fn pin_supervisor(record: &mut Value) -> Result<(), String> {
    let pid = std::process::id();
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), pid)
        .ok_or("cannot identify the batch supervisor")?;
    record["supervisor_pid"] = json!(pid);
    record["supervisor_pid_start"] = json!(start);
    Ok(())
}

/// Render the private step inputs and run them on the admitted host.
fn registered_steps(
    request: &Value,
    path: &Path,
    state: &Path,
    directory: &Path,
) -> Result<(), String> {
    let record = &request["record"];
    let card = &request["card"];
    let pins = &card["batch_steps"];
    let brief = directory.join("batch-brief.md");
    pg_worker_core::run::record_io::atomic_write_private(
        &brief,
        text(request, "prompt")?.as_bytes(),
    )
    .map_err(|error| error.to_string())?;
    let steps = directory.join("batch-steps.json");
    let mut args = Vec::new();
    for (flag, value) in [
        ("--repo", text(record, "repo")?),
        ("--batch-key", text(pins, "batch_key")?),
        ("--base", text(pins, "base")?),
        ("--brief", brief.to_str().ok_or("brief path is not UTF-8")?),
        ("--steps", steps.to_str().ok_or("steps path is not UTF-8")?),
        (
            "--request",
            path.to_str().ok_or("request path is not UTF-8")?,
        ),
        ("--ci-class-command", text(pins, "ci_class_command")?),
        ("--train-join-command", text(pins, "train_join_command")?),
    ] {
        args.extend([flag.to_owned(), value.to_owned()]);
    }
    for item in card["item_keys"]
        .as_array()
        .ok_or("launcher roster missing")?
    {
        args.extend([
            "--item".into(),
            item.as_str().ok_or("invalid launcher item")?.into(),
        ]);
    }
    // This is the detached native process, before its step runner or child commands start.
    std::env::set_var("PATH", text(record, "tool_path")?);
    std::env::set_var("PLANGRAPH_HOST_NAME", text(record, "host")?);
    std::env::set_var("PLANGRAPH_SPAWN_STATE", state);
    let result = dispatch(&args, &mut std::io::stdout());
    if let Err(error) = &result {
        return Err(error.to_string());
    }
    report_exit(result)
}

/// Keep saved batch runs and waiting picks on the batch admission path.
pub(super) fn check_legacy(record: &Value) -> Result<(), String> {
    if record["batch_steps_file"].is_string() || feeder_pick::waiting_for_writer_cpu(record) {
        return Err("run is bound to batch-steps; use that command to resume".into());
    }
    Ok(())
}

pub(super) fn refuse_legacy(path: &Path) -> Result<(), String> {
    use pg_spawnd::record_file::{read_json, ReadError};
    match read_json(path) {
        Ok(record) => check_legacy(&record),
        Err(ReadError::Missing) => Ok(()),
        Err(ReadError::Invalid) => Err("cannot validate the existing native run record".into()),
    }
}

fn text<'a>(value: &'a Value, field: &str) -> Result<&'a str, String> {
    value[field]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("native batch request missing {field}"))
}

fn matches_record_path(request: &Value, expected: &Path) -> bool {
    request["record_path"]
        .as_str()
        .and_then(|path| Path::new(path).canonicalize().ok())
        .as_deref()
        == Some(expected)
}

fn validate_identity(
    request: &Value,
    record: &Value,
    id: &str,
    args: &Args,
    path: &Path,
) -> Result<(), String> {
    let card = &request["card"];
    let admitted = &request["record"];
    if !matches_record_path(request, path)
        || record["run_id"] != id
        || admitted["run_id"] != id
        || record["run_kind"] != "native-codex"
        || admitted["run_kind"] != "native-codex"
        || record["overflow_remote"] == true
        || record["origin_receipt"] == true
        || record["repo"] != json!(args.repo)
        || admitted["repo"] != record["repo"]
        || admitted["host"] != record["host"]
        || admitted["tool_path"] != record["tool_path"]
        || admitted["base_ref"] != record["base_ref"]
        || card["base_ref"] != record["base_ref"]
        || card["lane_admitted"] != true
        || card["item_keys"] != json!(args.items)
    {
        return Err("native request, run record, and ordered admission do not match".into());
    }
    let host = text(record, "host")?;
    let tools = text(record, "tool_path")?;
    if std::env::var("PLANGRAPH_HOST_NAME").as_deref() != Ok(host)
        || std::env::var("PATH").as_deref() != Ok(tools)
    {
        return Err("batch-steps requires the admitted local host and tool PATH".into());
    }
    match record["batch_steps_file"].as_str() {
        Some(pinned) if Path::new(pinned) == args.steps => Ok(()),
        Some(_) => Err("native run is bound to a different steps file".into()),
        None if record["status"] == "running"
            && record["pid"].is_null()
            && record["session_id"].is_null()
            && record["ended"].is_null() =>
        {
            Ok(())
        }
        None => Err("native run has already started outside batch-steps".into()),
    }
}

/// Find the request only under the configured state's real local run directory.
fn configured_run<'a>(
    state: &Path,
    request: &'a Path,
) -> Result<(PathBuf, &'a Path, &'a str), String> {
    let outside = "request is outside the configured native run directory";
    let state = state.canonicalize().map_err(|_| outside)?;
    let directory = request.parent().ok_or(outside)?;
    let id = directory
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|id| valid_run_id(id))
        .ok_or(outside)?;
    let expected = run_dir(&state, id).map_err(|_| outside)?;
    if expected != directory
        || directory.canonicalize().ok().as_deref() != Some(directory)
        || request != expected.join("native-request.json")
    {
        return Err(outside.into());
    }
    Ok((state, directory, id))
}

/// Validate a bound batch and require its saved CPU wait to clear before reserving drives.
fn admit(args: &Args) -> Result<(Admitted, Actions), String> {
    let state = pg_spawnd::state::resolve_state(None, |key| std::env::var_os(key))?;
    let (state, directory, id) = configured_run(&state, &args.request)?;
    let path = directory.join("record.json");
    let owner = crate::writer_control::supervisor_guard(&path)?;
    check_start_fence(&path)?;
    let request = commands::read_record(&args.request)?;
    let mut record = commands::read_record(&path)?;
    let reconciled =
        record["status"] == "failed" && record["reason"] == crate::lane_admit::ABANDONED;
    let awaiting_starter = (record["status"] == "running" || reconciled)
        && record["registration_starter_pid"].is_u64()
        && crate::lane_admit::awaiting_supervisor(&record);
    if awaiting_starter
        && (!record["registration_starter_start"].is_u64()
            || crate::lane_admit::check_starter(&record).is_ok())
    {
        return Err("writer awaits its supervisor".into());
    }
    let stale_owner = awaiting_starter.then(|| record.clone());
    if reconciled && awaiting_starter {
        record["status"] = json!("running");
        for field in ["ended", "exit_code", "reason", "error"] {
            record.as_object_mut().unwrap().remove(field);
        }
    }
    if request["start"] == true
        && record["batch_steps_file"].is_null()
        && !awaiting_starter
        && record["supervisor_pid"] != std::process::id()
    {
        return Err("writer awaits its supervisor".into());
    }
    validate_identity(&request, &record, id, args, &path)?;

    let card = &request["card"];
    let pins = &card["batch_steps"];
    if let Some(epochs) =
        pg_spawnd::lane_claim::supplied(card).map_err(|refusal| refusal.message)?
    {
        let reason = "batch-steps cannot resume with caller-supplied claim epochs";
        let matches = matches_supplied_admission(&state, id, card, args, &epochs)
            .map_err(|error| format!("{reason}; {error}"))?;
        if matches && !reconciled && record["status"] == "running" {
            let mut ended = record.clone();
            record_outcome(&mut ended, 2, Some(reason));
            pg_worker_core::run::lifecycle::publish_recovered(&state, &path, &record, &ended)
                .map_err(|error| format!("{reason}; could not finalize the run record: {error}"))?;
        }
        return Err(reason.into());
    }
    let launched = super::launch_claim::registered(card);
    if awaiting_starter && !launched {
        return Err("launcher admission missing".into());
    }
    let mut takeover_lock = None;
    if launched {
        let admission = chain_record::read::<Admission>(&state, id)
            .map_err(|error| error.to_string())?
            .filter(|receipt| {
                super::batch_services::launch_owned(&receipt.detail)
                    && (!awaiting_starter || receipt.common.state == "admitted")
            })
            .ok_or("launcher admission missing")?;
        super::launch_claim::bind(&admission, card, &args.items)?;
        let placed = record["host"].as_str().ok_or("writer computer missing")?;
        let same_host = admission.detail.computer == placed
            || crate::worker_liveness::registry().is_ok_and(|registry| {
                registry
                    .resolve(placed)
                    .is_some_and(|entry| entry.id == admission.detail.computer)
            });
        if card["admission_run_id"] != id
            || !same_host
            || card["batch_id"].as_str().unwrap_or(id) != admission.common.batch_id
        {
            return Err("launcher admission differs from the placed writer identity".into());
        }
        if awaiting_starter {
            takeover_lock = Some(super::launch_claim::lock_path(
                &state,
                &admission.common.batch_id,
                admission.detail.implicit_launch.as_deref(),
            ));
        }
    }
    if pins["base"] != args.base
        || pins["batch_key"] != args.batch_key
        || pins["ci_class_command"] != json!(args.ci_class_command)
        || pins["train_join_command"] != json!(args.train_join_command)
    {
        return Err("batch base, key, or provider differs from the admitted card".into());
    }
    // Any restart of a bound run skips the provider check, not only a terminal replay: the
    // card's pins are kept so a decommissioned provider cannot stop the saved run from being
    // re-reported. A provider that disappears mid-run then surfaces at `ci_class` or
    // `train_join`, not at admission.
    let resume = record["batch_steps_file"].is_string();
    require_providers(
        [
            args.ci_class_command.as_path(),
            args.train_join_command.as_path(),
        ],
        resume,
    )?;
    let lane = text(card, "push_ref")?;
    let branch = lane
        .strip_prefix("refs/heads/lane/")
        .filter(|name| !name.is_empty())
        .ok_or("batch requires an admitted lane push ref")?;
    let tools = text(&record, "tool_path")?.to_owned();
    let host_name = text(&record, "host")?.to_owned();
    let git = |argv: &[&str]| {
        output(
            Command::new("git")
                .current_dir(&args.repo)
                .env("PATH", &tools)
                .args(argv),
        )
    };
    git(&["check-ref-format", lane])?;
    let base = git(&[
        "rev-parse",
        "--verify",
        &format!("{}^{{commit}}", args.base),
    ])?;
    if base != args.base {
        return Err("batch base is not an exact local commit".into());
    }
    let origin = git(&["remote", "get-url", "origin"])?;
    let destination = pg_worker_core::lane_repo::destination(&args.repo, "origin")?;
    let repo = text(pins, "repo")?.to_ascii_lowercase();
    if destination.host.is_empty()
        || destination.path != repo
        || repo.split('/').count() != 2
        || pins["origin"] != origin
        || std::env::var("GH_REPO").is_ok_and(|value| !value.is_empty())
        || std::env::var("GH_HOST")
            .is_ok_and(|value| !value.is_empty() && value != destination.host)
    {
        return Err(
            "native batch origin or tool repository differs from the admitted repository".into(),
        );
    }
    if let Some(previous) = stale_owner {
        // A failed launch may have to fence this run while its child holds the journal.
        let lock = takeover_lock.expect("a stale starter has launcher admission");
        pg_worker_core::run::record_io::ensure_private_dir(
            lock.parent().expect("batch lock directory"),
        )
        .map_err(|error| error.to_string())?;
        let _takeover = pg_worker_core::lockfile::try_lock(&lock)
            .map_err(|error| error.to_string())?
            .ok_or("writer registration is still active")?;
        check_start_fence(&path)?;
        pin_supervisor(&mut record)?;
        if feeder_pick::waiting_for_writer_cpu(&previous) {
            record = feeder_pick::wait_for_cpu(
                &state,
                &path,
                &previous,
                record,
                feeder_pick::CpuWait::Takeover,
            )?;
        } else if Receipt::<Pick>::check_batch_route(card)? {
            let pick = chain_record::read::<Pick>(&state, id)
                .map_err(|error| error.to_string())?
                .ok_or("missing saved pick for first takeover")?;
            crate::lane_admit::check_supervisor_cutoff(&previous)?;
            let cutoff = crate::lane_admit::supervisor_work_deadline(&previous)?;
            pg_worker_core::run::lifecycle::publish_recovered_checked(
                &state,
                &path,
                &previous,
                &record,
                Some(cutoff),
                || {
                    crate::lane_admit::check_supervisor_cutoff(&previous)
                        .and_then(|()| feeder_pick::check_start(&pick))
                        .map_err(std::io::Error::other)
                },
            )
            .map_err(|error| error.to_string())?;
        } else {
            pg_worker_core::run::lifecycle::publish_recovered(&state, &path, &previous, &record)
                .map_err(|error| error.to_string())?;
        }
        if commands::read_record(&path)? != record {
            return Err("writer registration changed before takeover".into());
        }
    }
    if feeder_pick::waiting_for_writer_cpu(&record) {
        return Err("writer-start CPU wait has not been cleared".into());
    }
    // A resumed run stays on its drives; a new one takes the drives that have room for it.
    if resume {
        let placement = commands::cargo_admission(record.get("cargo_build"), true, &record)?;
        record["cargo_build"] = json!(placement);
    } else {
        // A requested start was sampled at registration or cleared the saved wait above.
        let sample_cpu = launched && request["start"] != true;
        let pin = request.get("cargo_build");
        let default = directory.join("worktree");
        if let Err(reason) = super::start_drives::reserve_drives(
            &state,
            &path,
            &mut record,
            pin,
            default,
            sample_cpu,
        ) {
            if crate::native_writer_cpu::reason(&reason).is_some() {
                crate::lane_admit::fail_supervisor_start(
                    &state,
                    &path,
                    &record,
                    &reason,
                    crate::lane_admit::supervisor_rollback_deadline(&record),
                );
            } else {
                commands::refuse_start(record, &path, 8, reason.clone())?;
            }
            return Err(reason);
        }
    }
    if !launched && !resume {
        let reason = "launcher admission missing".to_owned();
        commands::refuse_start(record, &path, 5, reason.clone())?;
        return Err(reason);
    }
    let worktree = Path::new(text(&record, "cwd")?).to_path_buf();
    record["review_dir"] = json!(directory.join("reviews"));
    pg_spawnd::lane_guard::publish_marker(&request, &mut record);
    let mut host = Host::from_request(&request, &record, path)?;
    host.configure(&request)?;
    if !resume && record["round_cause"].is_null() {
        let admission = crate::native_writer::rounds::admit(&state, &request, &mut record)?;
        host.save(&record)?;
        drop(admission);
    }
    let services = Services {
        repo: repo.clone(),
        batch: args.batch_key.clone(),
        base: base.clone(),
        run_id: id.into(),
        repo_dir: args.repo.clone(),
        tool_path: tools,
        claim_path: directory.join(if launched {
            "chain/admission.json"
        } else {
            "batch-steps-claim.json"
        }),
        ci: args.ci_class_command.clone(),
        train: args.train_join_command.clone(),
    };
    let actions = Actions::new(host, record, services, args, format!("lane/{branch}"));
    Ok((
        Admitted {
            repo_slug: repo,
            origin,
            run_id: id.into(),
            host: host_name,
            lane: lane.into(),
            worktree,
            items: args.items.clone(),
            base,
            journal: true,
            _owner: owner,
        },
        actions,
    ))
}

/// Identify the old local admission whose run may be finalized without releasing its epochs.
fn matches_supplied_admission(
    state: &Path,
    run: &str,
    card: &Value,
    args: &Args,
    epochs: &BTreeMap<String, u64>,
) -> Result<bool, String> {
    let Some(admission) =
        chain_record::read::<Admission>(state, run).map_err(|error| error.to_string())?
    else {
        return Ok(false);
    };
    if card["admission_run_id"] != run
        || card["batch_id"].as_str().unwrap_or(run) != admission.common.batch_id
        || admission.detail.epochs != *epochs
        || super::batch_services::launch_owned(&admission.detail)
        || !chain_record::owned(state, run, false).contains_key(Admission::FILE)
    {
        return Err("caller-supplied epochs do not match a local admission".into());
    }
    super::launch_claim::bind(&admission, card, &args.items)?;
    Ok(true)
}

/// A fresh run needs canonical provider executables; every restart (`resume`) keeps the card's
/// pins even after a provider was decommissioned. Such a missing provider is reported when its
/// step runs, not at admission.
fn require_providers(providers: [&Path; 2], resume: bool) -> Result<(), String> {
    if resume {
        return Ok(());
    }
    for provider in providers {
        if provider.canonicalize().ok().as_deref() != Some(provider) {
            return Err("batch providers must be canonical executables".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::require_providers;
    use std::fs;

    #[test]
    fn terminal_replay_tolerates_a_decommissioned_provider() {
        let dir = tempfile::tempdir().unwrap();
        let live = dir.path().join("provider");
        fs::write(&live, "").unwrap();
        let missing = dir.path().join("decommissioned");
        assert!(require_providers([live.as_path(), live.as_path()], false).is_ok());
        let gone = [missing.as_path(), missing.as_path()];
        assert!(require_providers(gone, false)
            .unwrap_err()
            .contains("canonical executables"));
        assert!(require_providers(gone, true).is_ok());
    }
}
