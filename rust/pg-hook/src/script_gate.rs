//! Classify pre-tool calls without executing command text.
#[path = "script_gate_paths.rs"]
mod paths;
#[path = "script_gate_register.rs"]
pub mod register;
#[path = "script_gate_shell.rs"]
mod shell;
#[path = "script_gate_writes.rs"]
mod writes;

#[path = "script_gate_authority.rs"]
pub mod authority;
pub use paths::is_script;
pub use shell::process_script;

use crate::controller::INPUT_LIMIT;
use pg_worker_core::run::record_io::append_private_whole;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    env, fs,
    io::{self, Read},
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
};

/// Shared command registration for clients that support executable hooks.
pub const HOOK_COMMAND: &str = r#"sh -c 'if test -x "$1"; then exec "$1" script-gate 5000 "$2" script-gate; fi; printf "SCRIPT-GATE-ALARM script-gate launcher unavailable\n" >&2' _ "$HOME/.local/bin/guard-hook" "$HOME/.local/share/plangraph/hooks/pg-hook""#;

/// Host policy provided by setup and shared by the hook and the counting command.
#[derive(Deserialize)]
pub struct Config {
    pub host: String,
    pub clones: Vec<PathBuf>,
    pub watch_roots: Vec<PathBuf>,
    pub main_checkout: PathBuf,
    #[serde(default)]
    pub launch_state: Option<PathBuf>,
    #[serde(default)]
    pub unit_directory: Option<PathBuf>,
    #[serde(default)]
    pub manifest_units: BTreeSet<String>,
}

impl Config {
    /// Read policy from the user configuration directory of the hook process.
    pub fn load() -> io::Result<Self> {
        let base = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .map_or_else(|| home().map(|home| home.join(".config")), Ok)?;
        let policy: Self = read_json(&base.join("plangraph/script-gate.json"))?;
        if policy.host.is_empty()
            || !policy
                .clones
                .iter()
                .chain(&policy.watch_roots)
                .chain(std::iter::once(&policy.main_checkout))
                .all(|path| path.is_absolute())
        {
            return Err(io::Error::other("invalid host policy"));
        }
        Ok(policy)
    }
}

/// Resolve the state directory once for the hook and the local maintenance commands.
pub fn state_dir() -> io::Result<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .map_or_else(|| home().map(|home| home.join(".local/state")), Ok)?;
    Ok(base.join("plangraph/script-gate"))
}

/// Use the home of the parent application, never fields in the tool payload.
fn home() -> io::Result<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("home unavailable"))
}

/// Decode a private host policy or cache without reporting its contents.
pub fn read_json<T: serde::de::DeserializeOwned>(file: &Path) -> io::Result<T> {
    let bytes = fs::read(file)?;
    serde_json::from_slice(&bytes).map_err(|_| io::Error::other("invalid JSON state"))
}

#[derive(Clone, Copy, Ord, PartialOrd, Eq, PartialEq, Serialize)]
enum Rule {
    G1,
    G2,
}

#[derive(Default)]
struct Call {
    rules: BTreeSet<Rule>,
    /// Files written by this call are never admitted by their current hashes.
    written: BTreeSet<PathBuf>,
    expiry: Option<&'static str>,
}

/// Read the client event, append a record, and raise an alarm on gate failure.
pub fn hook(input: impl Read) -> i32 {
    match catch_unwind(AssertUnwindSafe(|| inspect(input))) {
        Ok(Ok(())) => 0,
        failure => {
            let reason = match failure {
                Err(_) => "policy panicked",
                Ok(Err(reason)) => reason,
                Ok(Ok(())) => unreachable!(),
            };
            alarm(reason);
            0
        }
    }
}

/// Surface infrastructure failures even when the policy executable could not be started.
pub fn alarm(reason: &str) {
    eprintln!("SCRIPT-GATE-ALARM {reason}");
    if let Ok(state) = state_dir() {
        let _ = append_private_whole(
            &state.join("events.jsonl"),
            &event_bytes(json!({
                "at": now(), "decision": "alarm", "reason": reason,
            })),
        );
    }
}

/// Encode an append-only private row without copying any command or file contents.
fn event_bytes(event: Value) -> Vec<u8> {
    let mut row = event.to_string().into_bytes();
    row.push(b'\n');
    row
}

/// Return UTC time as seconds since the Unix epoch.
pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Normalize a client event and classify its operation in record mode.
fn inspect(input: impl Read) -> Result<(), &'static str> {
    let mut bytes = Vec::new();
    input
        .take(INPUT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "input unavailable")?;
    if bytes.len() as u64 > INPUT_LIMIT {
        return Err("input exceeds inspection limit");
    }
    let event: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid tool event")?;
    if event["hook_event_name"] != "PreToolUse" {
        return Ok(());
    }
    let tool = event["tool_name"].as_str().ok_or("tool name unavailable")?;
    let input = &event["tool_input"];
    let cfg = Config::load().map_err(|_| "host policy unavailable")?;
    let state = state_dir().map_err(|_| "state directory unavailable")?;
    let cwd = event["cwd"]
        .as_str()
        .map(PathBuf::from)
        .or_else(|| env::current_dir().ok())
        .filter(|path| path.is_absolute())
        .ok_or("working directory unavailable")?;
    let context = paths::Context::new(&cfg, &cwd).map_err(|_| "invalid host paths")?;
    let register =
        register::Snapshot::load(&state, &cfg.host).map_err(|_| "register unavailable")?;
    let mut call = Call::default();
    match tool {
        "Bash" | "bash" | "shell" | "exec_command" => {
            let command = input["command"]
                .as_str()
                .or_else(|| input["cmd"].as_str())
                .ok_or("command unavailable")?;
            let context = context.with_workdir(input["workdir"].as_str());
            shell::inspect(command, context, &register, &cfg.main_checkout, &mut call);
        }
        _ => writes::check_tool(tool, input, &context, &mut call),
    }
    append_private_whole(
        &state.join("events.jsonl"),
        &event_bytes(json!({
            "at": now(), "host": cfg.host, "decision": "record", "rules": call.rules,
            "expiry": call.expiry,
        })),
    )
    .map_err(|_| "event could not be recorded")
}
