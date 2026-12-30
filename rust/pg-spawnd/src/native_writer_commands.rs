use super::{native_writer, writer_effort, Driver, Host, WRITER_EFFORT};
use pg_worker_core::admission::writer_capacity_reason;
use pg_worker_core::cargo_build_target::{self, Placement};
use pg_worker_core::run::{
    lifecycle,
    record::{run_dir, valid_run_id},
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub(super) const UNCONFIRMED_CAPACITY_REFUSAL: &str = "native capacity refusal unconfirmed:";

#[cfg(all(test, target_os = "linux"))]
#[path = "native_writer_resume_supervisor_tests.rs"]
mod resume_supervisor_tests;

#[path = "native_writer_resume.rs"]
mod local_resume;
pub(crate) use local_resume::resume;

pub(super) fn read_record(path: &Path) -> Result<Value, String> {
    crate::records::read_record_file(path)
        .map_err(|error| error.into_error_data().message.into_owned())
}

/// Use the receiver's build configuration for launch and saved-run admission.
pub(super) fn cargo_admission(
    value: Option<&Value>,
    resume: bool,
    record: &Value,
) -> Result<Placement, String> {
    let pin = value
        .map(|value| serde_json::from_value::<Placement>(value.clone()))
        .transpose()
        .map_err(|_| "disk_low: invalid admitted cargo target")?;
    let host = record["host"].as_str().unwrap_or("local");
    cargo_build_target::resolve_native(pin.as_ref(), resume, host)
        .map_err(|error| error.to_string())
}

/// Record the native writer process as the owner and supervisor of this activation.
pub(super) fn mark_process(record: &mut Value) {
    let pid = std::process::id();
    record["pid"] = json!(pid);
    record["supervisor_pid"] = json!(pid);
    let fields = record.as_object_mut().unwrap();
    fields.remove("pid_start");
    fields.remove("supervisor_pid_start");
    fields.remove("capacity_wait");
    fields.remove("writer_place_released");
    fields.remove("review_wait_started");
    #[cfg(target_os = "linux")]
    if let Some(ticks) = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), pid) {
        fields.insert("pid_start".into(), json!(ticks));
        fields.insert("supervisor_pid_start".into(), json!(ticks));
    }
}

const MAIN_BASE: &str = "refs/heads/main";

/// Choose main unless the card justifies a pinned alternative.
fn writer_base(record: &Value, card: &Value) -> Result<String, String> {
    if let Some((base, _)) = super::merge::request(card)? {
        return Ok(base.into());
    }
    let Some(base) = record["base_ref"].as_str().filter(|base| !base.is_empty()) else {
        return Ok(MAIN_BASE.into());
    };
    // The transport rewrites a pinned source checkout to a content-addressed placement ref.
    let placement = base
        .strip_prefix("refs/heads/plangraph-placement/")
        .is_some_and(|name| name.len() == 32 && name.bytes().all(|byte| byte.is_ascii_hexdigit()))
        && card["lane_admitted"] == true;
    if base == MAIN_BASE
        || placement
        || card["base_reason"]
            .as_str()
            .is_some_and(|why| !why.trim().is_empty())
    {
        Ok(base.into())
    } else {
        Err(format!(
            "native writer: base_ref {base} requires base_reason (default {MAIN_BASE})"
        ))
    }
}

impl Host {
    pub(super) fn from_request(
        request: &Value,
        record: &Value,
        record_path: PathBuf,
    ) -> Result<Self, String> {
        let state = record_path
            .ancestors()
            .nth(3)
            .ok_or("record_path has no state root")?
            .to_owned();
        let cwd = PathBuf::from(record["cwd"].as_str().ok_or("worktree path missing")?);
        let reviews = record["review_dir"]
            .as_str()
            .or_else(|| request["card"]["review_dir"].as_str())
            .map(PathBuf::from)
            .unwrap_or_else(|| cwd.join("reviews"));
        Ok(Self {
            cargo_slot: Default::default(),
            #[cfg(test)]
            fixture_build: Default::default(),
            repo: PathBuf::from(record["repo"].as_str().ok_or("repo missing")?),
            run_id: record["run_id"]
                .as_str()
                .filter(|id| valid_run_id(id))
                .ok_or("invalid run id")?
                .into(),
            cwd,
            lab: Default::default(),
            reviews,
            record_path,
            base_ref: record["base_ref"]
                .as_str()
                .filter(|base| !base.is_empty())
                .unwrap_or(MAIN_BASE)
                .into(),
            merge_other: None,
            tool_path: record["tool_path"]
                .as_str()
                .ok_or("tool PATH missing")?
                .into(),
            effort: WRITER_EFFORT.into(),
            state,
            brief: request["prompt"].as_str().unwrap_or("").into(),
            push_ref: request["card"]["push_ref"].as_str().map(str::to_owned),
            #[cfg(test)]
            fast_checks_stand_in: None,
            reviews_started: 0,
            review_override: None,
            review_cli: super::review::review_cli()?,
            python_src: None,
        })
    }

    pub(super) fn configure(&mut self, request: &Value) -> Result<(), String> {
        crate::card_sandbox::refuse(&request["card"])?;
        super::check_push_ref(&request["card"])?;
        if let Some((base, other)) = super::merge::request(&request["card"])? {
            self.base_ref = base.into();
            self.merge_other = Some(other.into());
        }
        self.configure_lab(&request["card"])?;
        self.brief = pg_spawnd::batch_writer_brief::render_in(
            request["prompt"].as_str().ok_or("prompt missing")?,
            // A fresh launch renders before its worktree exists: the host repository is the checkout.
            &self.repo,
        )?
        .into_owned();
        if let Some(files) = request["card"]["files"].as_array() {
            let paths = files.iter().filter_map(Value::as_str).collect::<Vec<_>>();
            let required =
                pg_spawnd::batch_writer_brief::named_tests(&self.repo, &self.repo, &paths)?;
            pg_spawnd::batch_writer_brief::include_required_tests(&mut self.brief, &required)?;
        }
        self.effort = writer_effort(&request["card"])?;
        self.review_override = super::review_route::review_override(&request["card"])?;
        Ok(())
    }
}

/// Start the admitted native writer after reserving its drives under the host lock.
pub(crate) fn execute(args: Vec<String>) -> Result<(), String> {
    if cfg!(windows) {
        return Err("native writer requires the POSIX overflow transport in slice 1".into());
    }
    let [request_path] = args.as_slice() else {
        return Err("native-writer requires a private request file".into());
    };
    let (request, request_digest) =
        crate::native_writer_scope::read_request(Path::new(request_path))?;
    #[cfg(target_os = "linux")]
    if request["state_root"].is_string() && super::launch_claim::registered(&request["card"]) {
        return match super::batch_steps::start_registered(&request, Path::new(request_path)) {
            Err(reason) if crate::native_writer_cpu::reason(&reason).is_some() => {
                eprintln!("{reason}");
                std::process::exit(crate::native_writer_cpu::BATCH_EXIT_CODE);
            }
            result => result,
        };
    }
    let record_path = PathBuf::from(
        request["record_path"]
            .as_str()
            .ok_or("record_path missing")?,
    );
    let _owner = crate::writer_control::supervisor_guard(&record_path)?;
    fence_receiver_replay(&record_path)?;
    #[cfg(target_os = "linux")]
    super::batch_steps::refuse_legacy(&record_path)?;
    let mut record = request["record"].clone();
    if let Some(fields) = record.as_object_mut() {
        fields.remove("receiver_capacity_refused");
        fields.remove("receiver_refusal_adapter");
    }
    crate::records::bind_writer_paths(&mut record, &request["card"]);
    record["native_request_sha256"] = json!(request_digest);
    let directory = record_path.parent().ok_or("record directory missing")?;
    if let Err(reason) = crate::card_sandbox::refuse(&request["card"]) {
        // No disk is selected for a card that is refused: the terminal record names the sandbox.
        return refuse_card(record, &record_path, reason);
    }
    record["run_id"]
        .as_str()
        .filter(|id| valid_run_id(id))
        .ok_or("invalid run id")?;
    let default = directory.join("worktree");
    let state = record_path
        .ancestors()
        .nth(3)
        .ok_or("record_path has no state root")?;
    let pin = request.get("cargo_build");
    if let Err(reason) =
        super::start_drives::reserve_drives(state, &record_path, &mut record, pin, default, true)
    {
        if drive_start_uncertain(&reason) || !record["pid"].is_null() {
            return Err(reason);
        }
        if writer_capacity_reason(&reason).is_some() {
            let cpu = crate::native_writer_cpu::reason(&reason).is_some();
            let code = if cpu {
                crate::native_writer_cpu::EXIT_CODE
            } else {
                8
            };
            refuse_receiver(
                &record_path,
                Path::new(request_path),
                &request["card"],
                record,
                code,
                &reason,
            )?;
            return if cpu { Err(reason) } else { Ok(()) };
        }
        return refuse_start(record, &record_path, 8, reason);
    }
    execute_request(&request, record)
}

fn refuse_card(mut record: Value, record_path: &Path, reason: String) -> Result<(), String> {
    record["requested_model"] = json!(super::WRITER_MODEL);
    refuse_start(record, record_path, 5, reason)
}

/// A cancellation or failed reservation readback gives no authority to end the current owner.
pub(super) fn drive_start_uncertain(reason: &str) -> bool {
    matches!(
        reason,
        "native startup cancelled" | "writer drive reservation is no longer active"
    ) || reason.starts_with("disk_low: could not publish writer drive reservation:")
        || reason.starts_with(UNCONFIRMED_CAPACITY_REFUSAL)
}

/// A startup snapshot has no active writer or published reservation.
pub(super) fn unreserved(record: &Value) -> bool {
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

/// Keep a published grant-return receipt terminal even when the same request is replayed.
fn fence_receiver_replay(path: &Path) -> Result<(), String> {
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
fn refuse_receiver(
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
    if path != expected.join("record.json")
        || !request_path.canonicalize().is_ok_and(|file| {
            expected
                .canonicalize()
                .is_ok_and(|dir| file == dir.join("native-request.json"))
        })
    {
        return Err("native receiver request does not name its saved run".into());
    }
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
    if saved["role"] == "implement"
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

/// Publish a terminal receipt only while the admitted startup snapshot is still current.
pub(super) fn publish_bound_refusal(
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

/// Publish the end of a run that was refused before its writer started, so that its record
/// holds no room.
pub(super) fn refuse_start(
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
pub(super) fn start_refusal(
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
    Ok(record)
}

/// Resume an ordinary writer from its verified request and saved placement.
pub(crate) fn resume_saved(args: Vec<String>) -> Result<(), String> {
    let [record] = args.as_slice() else {
        return Err("usage: pg-spawnd writer-resume RECORD".into());
    };
    let record = Path::new(record);
    let request_path = record
        .parent()
        .ok_or("writer record directory missing")?
        .join("native-request.json");
    let _supervisor = crate::writer_control::supervisor_guard(record)?;
    let prior = read_record(record)?;
    let request = crate::native_writer_scope::read_verified_request(&prior, &request_path)?;
    let requested = request["record_path"]
        .as_str()
        .ok_or("writer request record path missing")?;
    if Path::new(requested)
        .canonicalize()
        .ok()
        .zip(record.canonicalize().ok())
        .is_none_or(|(a, b)| a != b)
    {
        return Err("saved writer request names another record".into());
    }
    crate::card_sandbox::refuse(&request["card"])?;
    if let Some(reason) = native_writer::rounds::resume_stop(&prior) {
        return Err(format!(
            "{reason}: native writer stopped by the batch ledger"
        ));
    }
    #[cfg(target_os = "linux")]
    super::batch_steps::check_legacy(&prior)?;
    let placement = cargo_admission(prior.get("cargo_build"), true, &prior)?;
    let mut resumed = crate::writer_control::take_resume(record)?;
    resumed.as_object().ok_or("invalid saved writer record")?;
    native_writer::clear_ended(&mut resumed, native_writer::SAVED_REOPEN_FIELDS);
    resumed["status"] = json!("running");
    resumed["cargo_build"] = json!(placement);
    crate::records::bind_writer_paths(&mut resumed, &request["card"]);
    execute_request(&request, resumed)
}

/// Claim the writer's items and run the prepared activation.
fn execute_request(request: &Value, mut record: Value) -> Result<(), String> {
    let record_path = PathBuf::from(
        request["record_path"]
            .as_str()
            .ok_or("record_path missing")?,
    );
    pg_worker_core::priority::enter(pg_worker_core::priority::Class::AGENT);
    mark_process(&mut record);
    pg_spawnd::lane_guard::publish_marker(request, &mut record);
    // Claim before anything starts the writer; every early return below releases it.
    let claims = match claim_run(&record_path, &request["card"], &mut record) {
        Ok(claims) => claims,
        Err(reason) => return refuse_start(record, &record_path, 5, reason),
    };
    let mut host = Host::from_request(request, &record, record_path)?;
    if let Err(reason) = host.configure(request) {
        record["status"] = json!("failed");
        record["exit_code"] = json!(5);
        record["reason"] = json!(reason);
        return host.save(&record);
    }
    if let Some((leg, reason)) = &host.review_override {
        record["requested_review_leg"] = json!(leg);
        record["review_override_reason"] = json!(reason);
    }
    record["effort"] = json!(host.effort);
    record["requested_model"] = json!(super::WRITER_MODEL);
    if let Some(other) = &host.merge_other {
        record["merge"] = json!({"base": host.base_ref, "other": other});
    }
    if record["plan"].is_object() {
        record["plan"]["legs"] = json!([{"id":"native-codex", "model":super::WRITER_MODEL,
                                         "harness":"codex", "effort":host.effort}]);
        record["plan"]["static_v0"] = json!("native-codex");
    }
    record["cwd"] = json!(host.cwd);
    record["review_dir"] = json!(host.reviews);
    if let Some(reference) = request["card"]["push_ref"].as_str() {
        record["push_ref"] = json!(reference);
    }
    host.bind_writer_artifact_paths(&mut record);
    match writer_base(&record, &request["card"]) {
        Ok(base) => host.base_ref = base,
        Err(reason) => {
            record["status"] = json!("refused");
            record["exit_code"] = json!(5);
            record["reason"] = json!(reason);
            return host.save(&record);
        }
    }
    let admission = if record["round_cause"].is_null() {
        match native_writer::rounds::admit(&host.state, request, &mut record) {
            Ok(admission) => Some(admission),
            Err(reason) => return refuse_card(record, &host.record_path, reason),
        }
    } else {
        None
    };
    host.save(&record)?;
    drop(admission);
    let brief = host.brief.clone();
    claims.end(&native_writer::run(&mut host, record, &brief));
    Ok(())
}

/// Take the Keeper claims of the run at `record_path`, as `lane_claim::for_run` says.
fn claim_run(
    record_path: &Path,
    card: &Value,
    record: &mut Value,
) -> Result<pg_spawnd::lane_claim::Claims, String> {
    let directory = record_path.parent().ok_or("record directory missing")?;
    let login = pg_spawnd::lane_keeper::login();
    // A scope addition was admitted because the launch parent holds the claim on its key.
    let parent = record["keeper_parent_principal"].as_str();
    let parent = parent.map_or_else(Default::default, |parent| {
        crate::native_writer_scope::admitted_keys(record)
            .into_iter()
            .map(|key| (key, parent.to_owned()))
            .collect()
    });
    pg_spawnd::lane_claim::for_run(login, directory, card, record, parent)
}

#[cfg(test)]
#[path = "native_writer_base_policy_tests.rs"]
mod policy_tests;

#[test]
fn fix_bhxe_merge_card_base_takes_precedence_over_the_spawn_record() {
    let card = json!({"merge":{"base":"refs/heads/repair","other":"refs/heads/main"}});
    for recorded in ["", "refs/heads/unrelated"] {
        assert_eq!(
            writer_base(&json!({"base_ref":recorded}), &card).unwrap(),
            "refs/heads/repair"
        );
    }
}
