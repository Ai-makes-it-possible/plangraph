//! Route a local writer round to the native owner with the saved request pins.

use serde_json::{json, Value};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const MAX_PROMPT: usize = 1024 * 1024;

struct Options<'a> {
    id: &'a str,
    prompt: Option<PathBuf>,
    items: Vec<&'a str>,
    decision: Option<&'a str>,
}

fn options(args: &[OsString], recheck: bool) -> Option<Options<'_>> {
    let mut id = None;
    let mut prompt = None;
    let mut items = Vec::new();
    let mut decision = None;
    let mut flags = args.iter();
    while let Some(arg) = flags.next() {
        if arg == "--" {
            id = flags.next()?.to_str().filter(|_| id.is_none());
            if flags.next().is_some() {
                return None;
            }
            break;
        }
        let text = arg.to_str()?;
        if !text.starts_with('-') && id.is_none() {
            id = Some(text);
            continue;
        }
        let (name, inline) = text.split_once('=').map_or((text, None), |(name, value)| {
            (name, Some(OsStr::new(value)))
        });
        if recheck || name.len() < 3 || !name.starts_with("--") {
            return None;
        }
        let mut value = || inline.or_else(|| flags.next().map(OsString::as_os_str));
        if "--prompt-file".starts_with(name) {
            prompt = Some(PathBuf::from(value()?));
        } else if "--add-item".starts_with(name) {
            items.push(value()?.to_str()?);
        } else if "--decision".starts_with(name) {
            decision = Some(value()?.to_str()?);
        } else {
            return None;
        }
    }
    (recheck == prompt.is_none()).then_some(Options {
        id: id?,
        prompt,
        items,
        decision,
    })
}

/// Use the owner protocol for an existing local writer; remote mirrors stay with their current ingress.
pub(super) fn installed(args: &[OsString], out: &mut dyn Write) -> Option<Result<i32, String>> {
    let (state, command) = crate::dispatch_args::parts(args);
    let [verb, args @ ..] = command else {
        return None;
    };
    let opts = options(args, verb == "recheck")?;
    let state = match crate::state::resolve_state(state, |key| std::env::var_os(key)) {
        Ok(state) => state,
        Err(error) => return Some(Err(error)),
    };
    let directory = pg_worker_core::run::record::run_dir(&state, opts.id).ok()?;
    let path = directory.join("record.json");
    let prior = crate::records::read_record_file(&path).ok()?;
    if prior["run_kind"] != "native-codex"
        || pg_worker_core::run::review_signal::is_origin_copy(&prior)
    {
        return None;
    }
    Some(run(opts, &state, &path, &prior, out))
}

fn run(
    opts: Options<'_>,
    state: &Path,
    path: &Path,
    prior: &Value,
    out: &mut dyn Write,
) -> Result<i32, String> {
    let request = match request_body(&opts, prior) {
        Ok(body) => body,
        Err(error) => {
            eprintln!("{error}");
            return Ok(1);
        }
    };
    let mut command = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    command
        .args(["resume-local", opts.id, "--state"])
        .arg(state);
    let (code, bytes, _) =
        crate::adapter::run_command_input(command, Duration::from_secs(10), Some(&request))
            .map_err(|error| error.into_error_data().message.into_owned())?;
    if code != 0 {
        return Err("local resume acknowledgement unavailable; retry the same request".into());
    }
    let ack: Value =
        serde_json::from_slice(&bytes).map_err(|_| "invalid native resume acknowledgement")?;
    if ack["run_id"] == opts.id && ack["ok"] == false && ack["error"].is_string() {
        super::write_json(out, &ack)?;
        return Ok(2);
    }
    let expected_round = prior
        .get("resume_number")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        + 1;
    if ack["ok"] != true
        || ack["run_id"] != opts.id
        || ack["resume_number"] != expected_round
        || ack["started"]
            .as_f64()
            .is_none_or(|value| !value.is_finite() || value <= 0.0)
    {
        return Err("invalid native resume acknowledgement".into());
    }
    let current = crate::records::read_record_file(path)
        .map_err(|error| error.into_error_data().message.into_owned())?;
    super::write_json(out, &current)?;
    Ok(super::saved_code(&current).unwrap_or(if current["status"] == "running" { 0 } else { 1 }))
}

fn request_body(opts: &Options<'_>, prior: &Value) -> Result<String, String> {
    let round = prior.get("resume_number").map_or(Some(0), Value::as_u64);
    let head = prior["final_head"].as_str();
    if prior["role"] != "implement"
        || ["host", "session_id", "cwd"]
            .iter()
            .any(|key| prior[*key].as_str().is_none_or(str::is_empty))
        || !(head.is_some_and(|value| !value.is_empty())
            || (prior["status"] == "cancelled" && prior["final_head"].is_null()))
    {
        return Err(
            "resume requires a native writer record with host, session, worktree and head".into(),
        );
    }
    let round = round
        .filter(|value| *value < u64::MAX)
        .filter(|_| {
            !prior["ended"].is_null()
                && matches!(
                    prior["status"].as_str(),
                    Some("completed" | "failed" | "cancelled")
                )
        })
        .ok_or("native writer has no ended round to resume")?;
    let recheck = opts.prompt.is_none();
    let prompt = if let Some(path) = &opts.prompt {
        let mut bytes = Vec::new();
        File::open(path)
            .and_then(|file| file.take((MAX_PROMPT + 1) as u64).read_to_end(&mut bytes))
            .map_err(|_| "cannot read resume prompt")?;
        if bytes.len() > MAX_PROMPT {
            return Err("resume prompt must contain between 1 byte and 1 MiB of text".into());
        }
        String::from_utf8(bytes).map_err(|_| "resume prompt must be UTF-8")?
    } else {
        String::new()
    };
    let body = json!({
        "host":prior["host"], "session_id":prior["session_id"], "cwd":prior["cwd"],
        "final_head":prior["final_head"], "resume_number":round, "prompt":prompt,
        "recheck":recheck, "add_items":opts.items, "decision":opts.decision,
    })
    .to_string();
    crate::native_writer_remote_resume::Request::read(body.as_bytes())?;
    Ok(body)
}
