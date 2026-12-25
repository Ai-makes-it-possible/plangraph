use super::{native_writer, writer_effort, Driver, Host, WRITER_EFFORT};
#[cfg(unix)]
use crate::native_writer_remote_resume as remote_resume;
use pg_worker_core::cargo_build_target::{self, Placement};
use pg_worker_core::run::record::{run_dir, valid_run_id};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[cfg(all(test, target_os = "linux"))]
#[path = "native_writer_resume_supervisor_tests.rs"]
mod resume_supervisor_tests;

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

/// Choose the last green alpha run base unless the card justifies a pinned alternative.
fn writer_base(record: &Value, card: &Value) -> Result<String, String> {
    const GOOD: &str = "refs/heads/alpha-good";
    if let Some((base, _)) = super::merge::request(card)? {
        return Ok(base.into());
    }
    let Some(base) = record["base_ref"].as_str().filter(|base| !base.is_empty()) else {
        return Ok(GOOD.into());
    };
    // The transport rewrites a pinned source checkout to a content-addressed placement ref.
    let placement = base
        .strip_prefix("refs/heads/plangraph-placement/")
        .is_some_and(|name| name.len() == 32 && name.bytes().all(|byte| byte.is_ascii_hexdigit()))
        && card["lane_admitted"] == true;
    if matches!(base, GOOD | "refs/heads/alpha")
        || placement
        || card["base_reason"]
            .as_str()
            .is_some_and(|why| !why.trim().is_empty())
    {
        Ok(base.into())
    } else {
        Err(format!(
            "native writer: non-alpha base_ref {base} requires base_reason"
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
                .unwrap_or("refs/heads/alpha-good")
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

pub(crate) fn execute(args: Vec<String>) -> Result<(), String> {
    if cfg!(windows) {
        return Err("native writer requires the POSIX overflow transport in slice 1".into());
    }
    let [request_path] = args.as_slice() else {
        return Err("native-writer requires a private request file".into());
    };
    let (request, request_digest) =
        crate::native_writer_scope::read_request(Path::new(request_path))?;
    let record_path = PathBuf::from(
        request["record_path"]
            .as_str()
            .ok_or("record_path missing")?,
    );
    let _owner = crate::writer_control::supervisor_guard(&record_path)?;
    #[cfg(target_os = "linux")]
    super::batch_steps::refuse_legacy(&record_path)?;
    let mut record = request["record"].clone();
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
    let admission = super::start_drives::start_drives(state, &record, pin, default);
    let (cwd, placement) = match admission {
        Ok(admission) => admission,
        Err(reason) => return refuse_start(record, &record_path, 8, reason),
    };
    record["cwd"] = json!(cwd);
    record["cargo_build"] = json!(placement);
    execute_request(&request, record)
}

fn refuse_card(mut record: Value, record_path: &Path, reason: String) -> Result<(), String> {
    record["requested_model"] = json!(super::WRITER_MODEL);
    refuse_start(record, record_path, 5, reason)
}

/// Publish the end of a run that was refused before its writer started, so that its record
/// holds no room.
pub(super) fn refuse_start(
    mut record: Value,
    record_path: &Path,
    exit_code: i32,
    reason: String,
) -> Result<(), String> {
    let state = record_path
        .ancestors()
        .nth(3)
        .ok_or("record_path has no state root")?;
    record["cwd"] = json!(record_path
        .parent()
        .ok_or("record directory missing")?
        .join("worktree"));
    record["status"] = json!("refused");
    record["exit_code"] = json!(exit_code);
    record["reason"] = json!(reason);
    record["ended"] = json!(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64());
    pg_worker_core::run::lifecycle::publish(state, record_path, &record)
        .map_err(|error| error.to_string())
}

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
    execute_request(&request, resumed)
}

fn execute_request(request: &Value, mut record: Value) -> Result<(), String> {
    let record_path = PathBuf::from(
        request["record_path"]
            .as_str()
            .ok_or("record_path missing")?,
    );
    pg_worker_core::priority::enter(pg_worker_core::priority::Class::AGENT);
    mark_process(&mut record);
    pg_spawnd::lane_guard::publish_marker(request, &mut record);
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
    for field in ["writer_status_path", "writer_slices_path"] {
        if let Some(path) = request["card"][field].as_str() {
            record[field] = json!(path);
        }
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
    native_writer::run(&mut host, record, &brief);
    Ok(())
}

#[cfg(test)]
#[test]
fn batch_fix_empty_writer_base_uses_green_alpha() {
    for card in [json!({}), json!({"base_reason":"explicit repair"})] {
        assert_eq!(
            writer_base(&json!({"base_ref": ""}), &card).unwrap(),
            "refs/heads/alpha-good",
        );
    }
}

#[test]
fn writer_base_defaults_to_green_alpha_and_requires_a_reason_for_main() {
    assert_eq!(
        writer_base(&json!({}), &json!({})).unwrap(),
        "refs/heads/alpha-good"
    );
    let main = json!({"base_ref": "refs/heads/main"});
    assert!(writer_base(&main, &json!({}))
        .unwrap_err()
        .contains("requires base_reason"));
    assert_eq!(
        writer_base(&main, &json!({"base_reason": "repair green alpha"})).unwrap(),
        "refs/heads/main"
    );
}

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

fn read_prompt(path: &Path) -> Result<String, String> {
    let mut text = String::new();
    crate::records::open_record(path)
        .and_then(|file| file.take(1024 * 1024 + 1).read_to_string(&mut text))
        .map_err(|e| format!("resume prompt unreadable: {e}"))?;
    if text.trim().is_empty() || text.len() > 1024 * 1024 {
        return Err("resume prompt must contain between 1 byte and 1 MiB of text".into());
    }
    Ok(text)
}

enum ResumeMode<'a> {
    PromptFile(&'a Path),
    #[cfg(unix)]
    Request(&'a remote_resume::Request, &'a mut dyn Write),
}

#[cfg(unix)]
impl ResumeMode<'_> {
    fn acknowledge(self, record: &Value) {
        if let Self::Request(_, output) = self {
            // Losing the reply cannot cancel an already-admitted round.
            let _ = writeln!(output, "{}", remote_resume::acknowledged(record));
            let _ = output.flush();
        }
    }
}

/// Resume the saved session once the owning supervisor has ended and its worktree is available.
fn reopen(state: &Path, id: &str, mode: ResumeMode<'_>) -> Result<Value, String> {
    let directory = run_dir(state, id).map_err(|_| "unknown run id")?;
    let path = directory.join("record.json");
    let _owner = crate::writer_control::supervisor_guard(&path).map_err(|reason| {
        let active = read_record(&path).unwrap_or(Value::Null);
        let lane = active["batch_key"]
            .as_str()
            .or(active["item_key"].as_str())
            .unwrap_or(id);
        let session = active["session_id"].as_str().unwrap_or("unknown");
        let reviewed = active["review"]["head"].as_str().unwrap_or("unknown");
        let current = active["cwd"]
            .as_str()
            .and_then(|cwd| pg_spawnd::head_gate::git(Path::new(cwd), &["rev-parse", "HEAD"]).ok());
        format!(
            "{reason}: lane {lane}, session {session}, reviewed head {reviewed}, actual head {}",
            current.as_deref().unwrap_or("unknown")
        )
    })?;
    let mut record = read_record(&path)?;
    #[cfg(target_os = "linux")]
    super::batch_steps::check_legacy(&record)?;
    if record["run_id"] != id
        || record["run_kind"] != "native-codex"
        || record["overflow_remote"] == true
        || record["origin_receipt"] == true
    {
        return Err("resume must run on the native writer's owning host".into());
    }
    #[cfg(unix)]
    if let ResumeMode::Request(request, _) = &mode {
        if request.check(id, &record)?.is_some() {
            mode.acknowledge(&record);
            return Ok(record);
        }
    }
    if !matches!(
        record["status"].as_str(),
        Some("completed" | "failed" | "cancelled")
    ) || !record["ended"].is_number()
        || record["survivors"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
    {
        return Err("native writer has no safely ended run to resume".into());
    }
    let session = record["session_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("run has no Codex session")?
        .to_owned();
    let request_path = directory.join("native-request.json");
    let request = crate::native_writer_scope::read_verified_request(&record, &request_path)?;
    if request["record"]["run_id"] != id {
        return Err("native request belongs to another run".into());
    }
    #[cfg(unix)]
    if matches!(mode, ResumeMode::Request(..)) && request["record"]["host"] != record["host"] {
        return Err("native request belongs to another host".into());
    }
    let mut host = Host::from_request(&request, &record, path)?;
    if !host.cwd.is_dir() {
        return Err("native writer worktree is gone".into());
    }
    host.configure(&request)?;
    let head = host.head()?;
    if let Some(reviewed) = record["review"]["head"]
        .as_str()
        .filter(|_| record["review"]["verdict"] == "REQUEST_CHANGES")
    {
        native_writer::verify_round_head(&mut host, &record, &session, reviewed)
            .map_err(|(_, reason)| reason)?;
    }
    // Cancellation can stop the supervisor before it records the worktree's HEAD.
    let cancelled_without_head = record["status"] == "cancelled" && record["final_head"].is_null();
    if !cancelled_without_head && record["final_head"] != head {
        return Err("native worktree HEAD differs from the ended run".into());
    }
    let placement = cargo_admission(record.get("cargo_build"), true, &record)?;
    host.worktree_free()?
        .require(native_writer::DISK_FLOOR_GB)?;
    let recheck = match &mode {
        #[cfg(unix)]
        ResumeMode::Request(request, _) => request.recheck,
        ResumeMode::PromptFile(_) => false,
    };
    if !recheck {
        if let Some(reason) = native_writer::rounds::resume_stop(&record) {
            return Err(format!(
                "{reason}: native writer stopped by the batch ledger"
            ));
        }
    }
    let prompt = match &mode {
        ResumeMode::PromptFile(path) => read_prompt(path)?,
        #[cfg(unix)]
        ResumeMode::Request(request, _) => {
            match crate::native_writer_scope::admit(
                state,
                &record,
                &request.add_items,
                request.decision.as_deref(),
            )? {
                Some(grant) => {
                    let prompt = format!(
                        "{}\nAuthorized by {}: {}.",
                        request.prompt,
                        grant.decision,
                        grant.add_items.join(", ")
                    );
                    crate::native_writer_scope::record_admission(&mut record, &grant);
                    prompt
                }
                None => request.prompt.clone(),
            }
        }
    };
    let log_offset = fs::metadata(directory.join("native.log"))
        .map_err(|e| format!("native session log unavailable: {e}"))?
        .len();
    host.reviews_started = record["reviews"].as_array().map_or(0, Vec::len);
    record["resume_from"] = json!({
        "head":head,"status":record["status"],"started":record["started"],
        "ended":record["ended"],"exit_code":record["exit_code"],"log_offset":log_offset
    });
    record["resume_number"] = json!(record["resume_number"]
        .as_u64()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or("resume number overflow")?);
    record["status"] = json!("running");
    record["cargo_build"] = json!(placement);
    record["started"] = json!(chrono::Utc::now().timestamp_millis() as f64 / 1000.0);
    record["review_rounds"] = json!(0);
    native_writer::clear_ended(&mut record, native_writer::RESUME_REOPEN_FIELDS);
    record.as_object_mut().unwrap().remove("final_head");
    record
        .as_object_mut()
        .unwrap()
        .remove("resume_prompt_sha256");
    #[cfg(unix)]
    if let ResumeMode::Request(request, _) = &mode {
        request.remember(&mut record);
    }
    mark_process(&mut record);
    host.save(&record)?;
    #[cfg(unix)]
    mode.acknowledge(&record);
    Ok(if recheck {
        native_writer::run_recheck(&mut host, record)
    } else {
        native_writer::run_resume(&mut host, record, &session, &prompt)
    })
}

#[cfg(unix)]
fn resume_from_stdin(state: &Path, id: &str, output: &mut dyn Write) -> Result<(), String> {
    let result = remote_resume::Request::read(std::io::stdin())
        .and_then(|request| reopen(state, id, ResumeMode::Request(&request, output)));
    if let Err(error) = result {
        writeln!(output, "{}", remote_resume::refused(id, error)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub(crate) fn resume(args: Vec<String>, output: &mut dyn Write) -> Result<(), String> {
    let usage = "usage: pg-spawnd resume RUN_ID --prompt-file PATH [--state PATH]";
    let mut args = args.iter().map(String::as_str);
    let id = args.next().ok_or(usage)?;
    if id == "--help" || id == "-h" {
        return writeln!(output, "{usage}").map_err(|e| e.to_string());
    }
    let mut prompt_path = None;
    let mut state = None;
    #[cfg(unix)]
    let mut request_stdin = false;
    while let Some(flag) = args.next() {
        match flag {
            "--prompt-file" if prompt_path.is_none() => {
                prompt_path = Some(args.next().ok_or(usage)?)
            }
            "--state" if state.is_none() => state = Some(args.next().ok_or(usage)?),
            #[cfg(unix)]
            "--request-stdin" if !request_stdin => request_stdin = true,
            _ => return Err(usage.into()),
        }
    }
    let state = crate::state::resolve_state(state, |key| std::env::var_os(key))?;
    #[cfg(unix)]
    if request_stdin {
        if prompt_path.is_some() {
            return Err(usage.into());
        }
        return resume_from_stdin(&state, id, output);
    }
    let prompt = Path::new(prompt_path.ok_or(usage)?);
    let directory = run_dir(&state, id).map_err(|_| "unknown run id")?;
    if !directory.join("record.json").exists() {
        return Err("unknown run id".into());
    }
    let record = reopen(&state, id, ResumeMode::PromptFile(prompt))?;
    writeln!(output, "{record}").map_err(|e| e.to_string())?;
    if record["status"] != "completed" {
        return Err(record["reason"]
            .as_str()
            .or_else(|| record["round_stop"].as_str())
            .unwrap_or("native resume failed")
            .into());
    }
    Ok(())
}
