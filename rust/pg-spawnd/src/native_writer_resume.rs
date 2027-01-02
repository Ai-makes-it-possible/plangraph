//! Resume of an ended native writer run on its owning host, from a prompt file or a request.

use super::{cargo_admission, claim_run, mark_process, native_writer, read_record, Driver, Host};
#[cfg(unix)]
use crate::native_writer_remote_resume as remote_resume;
use pg_worker_core::run::record::run_dir;
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

/// Read the prompt of a local resume: between one byte and 1 MiB of text.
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
    super::super::batch_steps::check_legacy(&record)?;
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
    let mut host = Host::from_request(&request, &record, path.clone())?;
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
            // Stop for landing: the receipt of the landing stop, as strict as ever. An ended run
            // verifies its own ended record and does not ask for that file.
            if let Ok(receipt) = crate::writer_control::stop_receipt(&path) {
                let proof = native_writer::rounds::Proof::Receipt(receipt);
                native_writer::rounds::stop_saved(state, &path, &record, &proof)?;
            } else if native_writer::rounds::tracked(&record)
                && matches!(record["status"].as_str(), Some("stopped" | "failed"))
            {
                let proof = native_writer::rounds::Proof::Live(reason);
                native_writer::rounds::stop_saved(state, &path, &record, &proof)?;
            }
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
    // The session count restarts; the review budget of the run does not.
    if native_writer::rounds::limited(&record) {
        record["review_rounds_carried"] = json!(native_writer::rounds::review_rounds_used(&record));
    }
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
    // A recheck starts no writer turn, so it claims nothing.
    let claims = if recheck {
        Default::default()
    } else {
        claim_run(
            &directory.join("record.json"),
            &request["card"],
            &mut record,
        )?
    };
    mark_process(&mut record);
    host.save(&record)?;
    #[cfg(unix)]
    mode.acknowledge(&record);
    let ended = if recheck {
        native_writer::run_recheck(&mut host, record)
    } else {
        native_writer::run_resume(&mut host, record, &session, &prompt)
    };
    claims.end(&ended);
    Ok(ended)
}

/// Serve one resume request from another host and answer a refusal in the same form.
#[cfg(unix)]
fn resume_from_stdin(state: &Path, id: &str, output: &mut dyn Write) -> Result<(), String> {
    let result = remote_resume::Request::read(std::io::stdin())
        .and_then(|request| reopen(state, id, ResumeMode::Request(&request, output)));
    if let Err(error) = result {
        writeln!(output, "{}", remote_resume::refused(id, error)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// `pg-spawnd resume`: reopen an ended native writer run on this host.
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
