//! Route a writer round to the native owner with the saved request pins.

#[path = "dispatch_resume_remote.rs"]
mod remote;

use serde_json::{json, Value};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
};
#[cfg(unix)]
use std::{process::Command, time::Duration};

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

/// Resume through the owner named by the saved writer receipt.
pub(crate) fn installed(args: &[OsString], out: &mut dyn Write) -> Result<i32, String> {
    dispatch(args, out, |flag| {
        crate::state::resolve_state(flag, |key| std::env::var_os(key))
    })
}

/// Match the state directory used by the checkout spawner, including empty environment values.
pub(crate) fn checkout(args: &[OsString], out: &mut dyn Write) -> Result<i32, String> {
    dispatch(args, out, |flag| {
        if let Some(path) = flag
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("PLANGRAPH_SPAWN_STATE").map(PathBuf::from))
        {
            return Ok(path);
        }
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|home| home.join(".local/state")))
            .map(|root| root.join("plangraph"))
            .ok_or_else(|| "cannot resolve spawner state directory".into())
    })
}

/// Validate the wrapper's arguments and send a request using its state directory.
fn dispatch(
    args: &[OsString],
    out: &mut dyn Write,
    resolve_state: impl FnOnce(Option<&str>) -> Result<PathBuf, String>,
) -> Result<i32, String> {
    let usage = "usage: plangraph-spawn [--state PATH] resume RUN_ID --prompt-file FILE [--add-item KEY] [--decision D-ID]\n       plangraph-spawn [--state PATH] recheck RUN_ID";
    let (state, command) = crate::dispatch_args::parts(args);
    crate::dispatch_args::require_utf8(&args[..args.len() - command.len()])?;
    let [verb, args @ ..] = command else {
        return Err(usage.into());
    };
    if verb != "resume" && verb != "recheck" {
        return Err(usage.into());
    }
    if args == ["--help"] || args == ["-h"] {
        return writeln!(out, "{usage}")
            .map(|()| 0)
            .map_err(|error| error.to_string());
    }
    let opts = options(args, verb == "recheck").ok_or(usage)?;
    let state = resolve_state(state)?;
    let Ok(directory) = pg_worker_core::run::record::run_dir(&state, opts.id) else {
        eprintln!("unknown run id");
        return Ok(1);
    };
    let path = directory.join("record.json");
    let Ok(prior) = crate::records::read_record_file(&path) else {
        eprintln!("unknown or invalid run record");
        return Ok(1);
    };
    run(&opts, &path, &prior, out, |body| {
        if pg_worker_core::run::review_signal::is_origin_copy(&prior) {
            remote::call(opts.id, &prior, body)
        } else {
            call_owner(&state, opts.id, body)
        }
    })
}

fn run(
    opts: &Options<'_>,
    path: &Path,
    prior: &Value,
    out: &mut dyn Write,
    call: impl FnOnce(&str) -> Result<(i32, Vec<u8>), String>,
) -> Result<i32, String> {
    let result = request_body(opts, prior)
        .and_then(|body| call(&body))
        .and_then(|(code, bytes)| read_reply(opts.id, path, prior, code, &bytes));
    let (row, code) = match result {
        Ok(result) => result,
        Err(error) => {
            eprintln!("{error}");
            return Ok(1);
        }
    };
    super::write_json(out, &row)?;
    Ok(code)
}

#[cfg(unix)]
fn call_owner(state: &Path, id: &str, request: &str) -> Result<(i32, Vec<u8>), String> {
    let mut command = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    command.args(["resume-local", id, "--state"]).arg(state);
    crate::adapter::run_command_input(command, Duration::from_secs(10), Some(request))
        .map(|(code, bytes, _)| (code, bytes))
        .map_err(|error| error.into_error_data().message.into_owned())
}

#[cfg(not(unix))]
fn call_owner(_: &Path, _: &str, _: &str) -> Result<(i32, Vec<u8>), String> {
    Err("local native writer resume requires a Unix owner".into())
}

fn read_reply(
    id: &str,
    path: &Path,
    prior: &Value,
    code: i32,
    bytes: &[u8],
) -> Result<(Value, i32), String> {
    if code != 0 {
        return Err("local resume acknowledgement unavailable; retry the same request".into());
    }
    let ack: Value =
        serde_json::from_slice(bytes).map_err(|_| "invalid native resume acknowledgement")?;
    if ack["run_id"] == id && ack["ok"] == false && ack["error"].is_string() {
        return Ok((ack, 2));
    }
    let expected_round = prior
        .get("resume_number")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        + 1;
    if ack["ok"] != true
        || ack["run_id"] != id
        || ack["resume_number"] != expected_round
        || ack["started"]
            .as_f64()
            .is_none_or(|value| !value.is_finite() || value <= 0.0)
    {
        return Err("invalid native resume acknowledgement".into());
    }
    let current = if pg_worker_core::run::review_signal::is_origin_copy(prior) {
        remote::project(path, prior, &ack)?
    } else {
        crate::records::read_record_file(path)
            .map_err(|error| error.into_error_data().message.into_owned())?
    };
    let code =
        super::saved_code(&current).unwrap_or(if current["status"] == "running" { 0 } else { 1 });
    Ok((current, code))
}

fn request_body(opts: &Options<'_>, prior: &Value) -> Result<String, String> {
    let round = prior.get("resume_number").map_or(Some(0), Value::as_u64);
    let head = prior["final_head"].as_str();
    if prior["run_kind"] != "native-codex"
        || prior["role"] != "implement"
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
        "recheck":recheck, "add_items":opts.items, "decision":opts.decision.filter(|value| !value.is_empty()),
    })
    .to_string();
    crate::native_writer_remote_resume::Request::read(body.as_bytes())?;
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_protocol_failures_exit_one_and_refusals_exit_two() {
        let state = tempfile::tempdir().unwrap();
        let path = state.path().join("missing-record.json");
        let opts = Options {
            id: "run-fixture",
            prompt: None,
            items: vec![],
            decision: Some(""),
        };
        let prior = json!({
            "run_kind":"native-codex", "role":"implement", "host":"fixture", "session_id":"fixture",
            "cwd":state.path(), "status":"failed", "ended":1,
            "final_head":"0123456789abcdef0123456789abcdef01234567",
        });
        let refused = json!({"ok":false,"run_id":"run-fixture","error":"owner refused"});
        for (reply, expected) in [
            (Err("owner timed out".into()), 1),
            (Ok((1, vec![])), 1),
            (Ok((0, b"broken acknowledgement".to_vec())), 1),
            (
                Ok((
                    0,
                    br#"{"ok":true,"run_id":"wrong","started":2,"resume_number":1}"#.to_vec(),
                )),
                1,
            ),
            (
                Ok((
                    0,
                    br#"{"ok":true,"run_id":"run-fixture","started":2,"resume_number":1}"#.to_vec(),
                )),
                1,
            ),
            (Ok((0, serde_json::to_vec(&refused).unwrap())), 2),
        ] {
            let mut out = Vec::new();
            assert_eq!(
                run(&opts, &path, &prior, &mut out, |request| {
                    let request =
                        crate::native_writer_remote_resume::Request::read(request.as_bytes())
                            .unwrap();
                    assert!(request.decision.is_none());
                    reply
                })
                .unwrap(),
                expected
            );
            if expected == 1 {
                assert!(out.is_empty());
            } else {
                assert_eq!(serde_json::from_slice::<Value>(&out).unwrap(), refused);
            }
        }
    }
}
