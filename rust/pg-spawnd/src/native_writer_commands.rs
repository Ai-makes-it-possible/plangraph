use super::{native_writer, writer_effort, Driver, Host, WRITER_EFFORT};
#[cfg(unix)]
use crate::native_writer_remote_resume as remote_resume;
use pg_worker_core::cargo_build_target::{self, Placement};
use pg_worker_core::run::record::{run_dir, valid_run_id};
use pg_worker_core::writer_families::{probe_review_helpers, ReviewPython};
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

pub(super) fn cargo_admission(value: Option<&Value>, resume: bool) -> Result<Placement, String> {
    let pin = value
        .map(|value| serde_json::from_value::<Placement>(value.clone()))
        .transpose()
        .map_err(|_| "disk_low: invalid admitted cargo target")?;
    match pin {
        Some(pin) if !resume => {
            pin.revalidate().map_err(|error| error.to_string())?;
            Ok(pin)
        }
        pin => cargo_build_target::resolve(pin.as_ref()).map_err(|error| error.to_string()),
    }
}

/// Record the native writer process as the owner and supervisor of this activation.
pub(super) fn mark_process(record: &mut Value) {
    let pid = std::process::id();
    record["pid"] = json!(pid);
    record["supervisor_pid"] = json!(pid);
    let fields = record.as_object_mut().unwrap();
    fields.remove("pid_start");
    fields.remove("supervisor_pid_start");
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
    /// Admit the review interpreter before rendering the brief or starting a writer turn.
    pub(super) fn configure_for_run(
        &mut self,
        request: &Value,
        record: &mut Value,
    ) -> Result<(), String> {
        crate::card_sandbox::refuse(&request["card"])?;
        let python = admit_review_python(record, &self.repo, &self.tool_path)
            .map_err(|reason| format!("review_interpreter_unavailable: {reason}"))?;
        if self.review_cli.is_empty() {
            self.review_cli = vec![
                python
                    .program
                    .to_str()
                    .ok_or("review_interpreter_unavailable: invalid interpreter path")?
                    .into(),
                "-P".into(),
                "-s".into(),
                "-m".into(),
                "plangraph.spawner.cli".into(),
            ];
        }
        self.configure_with_python(request, Some(&python))?;
        record["review_python"] = json!(python);
        Ok(())
    }
}

/// Select a pinned or managed interpreter from the owning supervisor and verify its imports.
pub(crate) fn admit_review_python(
    record: &Value,
    repo: &Path,
    tool_path: &str,
) -> Result<ReviewPython, String> {
    let registry = crate::prompt::repos();
    let entry = registry.get("plangraph");
    let checkout = entry.map_or_else(|| repo.to_owned(), |repo| PathBuf::from(&repo.root));
    let checkout = checkout.canonicalize().map_err(|error| error.to_string())?;
    let managed = entry
        .and_then(|repo| repo.python.as_ref())
        .map(PathBuf::from);
    let roots = entry
        .into_iter()
        .flat_map(|repo| &repo.import_roots)
        .map(|root| checkout.join(root))
        .collect::<Vec<_>>();
    let setting = std::env::var_os("PG_SPAWND_PYTHON").map(PathBuf::from);
    let python = if let Some(saved) = record.get("review_python").filter(|value| !value.is_null()) {
        let saved = ReviewPython::from_saved(saved)?;
        let expected = setting.as_ref().or_else(|| {
            (!saved.supervisor_override)
                .then_some(managed.as_ref())
                .flatten()
        });
        if saved.checkout != checkout
            || saved.roots != roots
            || expected.is_some_and(|path| *path != saved.program)
            || (expected.is_none() && !saved.supervisor_override)
        {
            return Err("saved interpreter does not match the owning host settings".into());
        }
        saved
    } else {
        let supervisor_override = setting.is_some();
        let program = setting
            .or(managed)
            .ok_or("owning host has no managed review interpreter")?;
        ReviewPython::admit(program, checkout, roots, supervisor_override)?
    };
    let command = || {
        let mut command = python.command();
        command.env("PATH", tool_path);
        command
    };
    probe_review_helpers(&command)?;
    let mut help = command();
    help.args(["-m", "plangraph.spawner.cli", "--help"])
        .stdin(std::process::Stdio::null());
    let output =
        pg_worker_core::host_command::capture(&mut help, std::time::Duration::from_secs(20))
            .map_err(|error| {
                format!("managed interpreter could not probe the review spawner: {error}")
            })?;
    if !output.status.success() {
        let detail = pg_worker_core::redact::redact(String::from_utf8_lossy(&output.stderr).trim());
        return Err(format!(
            "managed interpreter could not load the review spawner ({}): {detail}",
            output.status
        ));
    }
    Ok(python)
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

    /// Configure fixture hosts without process-wide interpreter configuration.
    #[cfg(test)]
    pub(super) fn configure(&mut self, request: &Value) -> Result<(), String> {
        self.configure_with_python(request, None)
    }

    /// Render the brief and inventory through the interpreter admitted for this activation.
    fn configure_with_python(
        &mut self,
        request: &Value,
        python: Option<&ReviewPython>,
    ) -> Result<(), String> {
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
            let required = self.named_tests(python, &self.repo, &paths)?;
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
    if let Some(fields) = record.as_object_mut() {
        fields.remove("review_python");
    }
    record["native_request_sha256"] = json!(request_digest);
    let directory = record_path.parent().ok_or("record directory missing")?;
    if let Err(reason) = crate::card_sandbox::refuse(&request["card"]) {
        // No disk is selected for a card that is refused: the terminal record names the sandbox.
        return refuse_card(record, &record_path, reason);
    }
    let id = record["run_id"]
        .as_str()
        .filter(|id| valid_run_id(id))
        .ok_or("invalid run id")?;
    let default = directory.join("worktree");
    let admission = (|| {
        let placement = cargo_admission(request.get("cargo_build"), false)?;
        let cwd = pg_worker_core::work_disks::worktree_disk()
            .map_err(|error| error.to_string())?
            .map_or_else(|| default.clone(), |(root, _)| root.join(id));
        Ok::<_, String>((cwd, placement))
    })();
    let (cwd, placement) = match admission {
        Ok(admission) => admission,
        Err(reason) => {
            record["cwd"] = json!(default);
            record["status"] = json!("refused");
            record["exit_code"] = json!(8);
            record["reason"] = json!(reason);
            return pg_worker_core::run::record_io::atomic_write_private(
                &record_path,
                record.to_string().as_bytes(),
            )
            .map_err(|error| error.to_string());
        }
    };
    record["cwd"] = json!(cwd);
    record["cargo_build"] = json!(placement);
    execute_request(&request, record)
}

fn refuse_card(mut record: Value, record_path: &Path, reason: String) -> Result<(), String> {
    let state = record_path
        .ancestors()
        .nth(3)
        .ok_or("record_path has no state root")?;
    record["cwd"] = json!(record_path
        .parent()
        .ok_or("record directory missing")?
        .join("worktree"));
    record["status"] = json!("refused");
    record["exit_code"] = json!(5);
    record["reason"] = json!(reason);
    record["requested_model"] = json!(super::WRITER_MODEL);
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
    #[cfg(target_os = "linux")]
    super::batch_steps::check_legacy(&prior)?;
    let placement = cargo_admission(prior.get("cargo_build"), true)?;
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
    mark_process(&mut record);
    pg_spawnd::lane_guard::publish_marker(request, &mut record);
    let mut host = Host::from_request(request, &record, record_path)?;
    if let Err(reason) = host.configure_for_run(request, &mut record) {
        record["status"] = json!("failed");
        record["exit_code"] = json!(5);
        record["reason"] = json!(reason);
        record["ended"] = json!(pg_worker_core::run::finalize::now());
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
    host.save(&record)?;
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
        Some("completed" | "failed" | "cancelled" | pg_worker_core::run::record::REVIEW_UNSEATED)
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
    host.configure_for_run(&request, &mut record)?;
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
    let placement = cargo_admission(record.get("cargo_build"), true)?;
    host.worktree_free()?
        .require(native_writer::DISK_FLOOR_GB)?;
    let recheck = match &mode {
        #[cfg(unix)]
        ResumeMode::Request(request, _) => request.recheck,
        ResumeMode::PromptFile(_) => false,
    };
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
