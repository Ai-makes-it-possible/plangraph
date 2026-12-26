//! Add the Codex tool gate without replacing existing hook registrations.
use super::Mode;
use pg_hook::script_gate::HOOK_COMMAND;
use pg_worker_core::run::record_io::atomic_write_private;
use serde_json::{json, Value};
use std::{fs, io, path::Path};

pub(super) const COMPONENT: &str = "script-gate-hooks";

const SERVICE: &str = "[Unit]\nDescription=Publish the Plangraph script gate count\n[Service]\nType=oneshot\nExecStart=%h/.local/bin/plangraph script-gate count --publish\n";
const TIMER: &str = "[Unit]\nDescription=Count Plangraph script gate activity hourly\n[Timer]\nOnCalendar=hourly\nPersistent=true\n[Install]\nWantedBy=timers.target\n";

/// Update the supported hook store and emit the program's hourly unit declarations.
pub(super) fn run(home: &Path, mode: Mode) -> (i32, Vec<String>) {
    match configure(home, mode) {
        Ok(drift) if mode == Mode::Check && drift => {
            (1, vec!["script-gate-hooks incomplete".into()])
        }
        Ok(true) if mode == Mode::DryRun => (0, vec!["script-gate-hooks would update".into()]),
        Ok(_) => (0, vec!["script-gate-hooks ok".into()]),
        Err(_) => (
            2,
            vec!["script-gate-hooks refused invalid or inaccessible configuration".into()],
        ),
    }
}

/// Validate existing settings before updating any files.
fn configure(home: &Path, mode: Mode) -> io::Result<bool> {
    let codex = std::env::var_os("CODEX_HOME").map_or_else(|| home.join(".codex"), Into::into);
    let path = codex.join("hooks.json");
    let mut settings = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).map_err(io::Error::other)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e),
    };
    let object = settings
        .as_object_mut()
        .ok_or_else(|| io::Error::other("invalid hooks"))?;
    let hooks = object
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| io::Error::other("invalid hooks"))?;
    let before = hooks
        .entry("PreToolUse")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| io::Error::other("invalid PreToolUse"))?;
    let entry =
        json!({"matcher":"Bash|apply_patch", "hooks":[{"type":"command", "command":HOOK_COMMAND}]});
    let hook_drift = !before.contains(&entry);
    if hook_drift {
        before.push(entry);
    }
    let units = home.join(".config/systemd/user");
    let mut drift = hook_drift;
    let mut changed = Vec::new();
    for (name, text) in [
        ("plangraph-script-gate.service", SERVICE),
        ("plangraph-script-gate.timer", TIMER),
    ] {
        let path = units.join(name);
        let existing = match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        if existing.as_deref() != Some(text.as_bytes()) {
            drift = true;
            changed.push((path, text));
        }
    }
    if mode == Mode::Apply {
        if hook_drift {
            let bytes = serde_json::to_vec_pretty(&settings).map_err(io::Error::other)?;
            atomic_write_private(&path, &bytes)?;
        }
        for (path, text) in changed {
            atomic_write_private(&path, text.as_bytes())?;
        }
    }
    Ok(drift)
}
