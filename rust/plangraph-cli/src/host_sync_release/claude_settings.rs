//! The release-owned message-route registration in user Claude settings.
use crate::atomic;
use serde_json::{json, Value};
use std::{
    env,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

const EVENT: &str = "PreToolUse";
const MATCHER: &str = "SendMessage";

/// Resolve the directory used by Claude, including its optional configuration override.
fn settings_path(home: &Path) -> PathBuf {
    let configured = env::var_os("CLAUDE_CONFIG_DIR");
    pg_session_resume::system::claude_config_dir(home, configured.as_deref().map(Path::new))
        .join("settings.json")
}

/// Read a regular settings file, with absence represented by an empty document.
fn read(path: &Path) -> io::Result<Value> {
    atomic::regular(path)?;
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| io::Error::other(format!("invalid Claude user settings: {error}"))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(json!({})),
        Err(error) => Err(error),
    }
}

/// Find the one route command, refusing duplicate route entries and malformed hook groups.
fn registration(settings: &Value) -> io::Result<Option<(&str, &Value, &Value)>> {
    let malformed = || io::Error::other("invalid Claude settings: expected structured hooks");
    let Some(hooks) = settings.as_object().ok_or_else(malformed)?.get("hooks") else {
        return Ok(None);
    };
    let mut route = None;
    for (event, groups) in hooks.as_object().ok_or_else(malformed)? {
        for group in groups.as_array().ok_or_else(malformed)? {
            if group
                .get("matcher")
                .is_some_and(|matcher| !matcher.is_string())
            {
                return Err(malformed());
            }
            for hook in group["hooks"].as_array().ok_or_else(malformed)? {
                hook.as_object().ok_or_else(malformed)?;
                if hook["type"] == "command" && !hook["command"].is_string() {
                    return Err(malformed());
                }
                let is_route = hook["command"].as_str().is_some_and(|command| {
                    command
                        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                        .any(|word| word == "message-route")
                });
                if is_route
                    && route
                        .replace((event.as_str(), &group["matcher"], hook))
                        .is_some()
                {
                    return Err(io::Error::other(
                        "duplicate Claude message-route registration",
                    ));
                }
            }
        }
    }
    Ok(route)
}

/// Take the exact blocking command from the pinned project settings.
pub(super) fn candidate(settings: &str) -> io::Result<Option<Value>> {
    let settings = serde_json::from_str(settings)?;
    match registration(&settings)? {
        None => Ok(None),
        Some((EVENT, matcher, hook))
            if matcher == MATCHER && hook["type"] == "command" && hook["onFailure"] == "block" =>
        {
            Ok(Some(hook.clone()))
        }
        Some(_) => Err(io::Error::other(
            "candidate Claude message-route registration must block on SendMessage",
        )),
    }
}

/// Verify the complete command and failure mode in user settings.
fn registered(settings: &Value, command: &Value) -> io::Result<bool> {
    match registration(settings)? {
        None => Ok(false),
        Some((EVENT, matcher, existing)) if matcher == MATCHER && existing == command => Ok(true),
        Some(_) => Err(io::Error::other(
            "incompatible Claude message-route registration",
        )),
    }
}

/// Report a missing registration independently of a missing executable.
pub(super) fn verify(home: &Path, command: &Value) -> io::Result<()> {
    verify_at(&settings_path(home), command)
}

/// Read back the exact path used for installation.
fn verify_at(path: &Path, command: &Value) -> io::Result<()> {
    if registered(&read(path)?, command)? {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "missing Claude message-route registration in {}",
            path.display()
        )))
    }
}

/// Hold the settings lock across journaling, binary publication and settings readback.
pub(super) struct Update {
    _lock: File,
    path: PathBuf,
    settings: Option<Value>,
}

impl Update {
    /// Read and merge before touching any installed executable.
    pub(super) fn prepare(home: &Path, command: &Value) -> io::Result<Self> {
        let path = settings_path(home);
        fs::create_dir_all(
            path.parent()
                .ok_or_else(|| io::Error::other("invalid Claude settings path"))?,
        )?;
        let lock = atomic::lock(&path)?;
        let mut settings = read(&path)?;
        let settings = if registered(&settings, command)? {
            None
        } else {
            let event = &mut settings["hooks"][EVENT];
            if event.is_null() {
                *event = json!([]);
            }
            let groups = event
                .as_array_mut()
                .ok_or_else(|| io::Error::other("invalid Claude PreToolUse hooks"))?;
            if let Some(group) = groups.iter_mut().find(|group| group["matcher"] == MATCHER) {
                group["hooks"]
                    .as_array_mut()
                    .expect("validated hook group")
                    .push(command.clone());
            } else {
                groups.push(json!({"matcher": MATCHER, "hooks": [command]}));
            }
            Some(settings)
        };
        Ok(Self {
            _lock: lock,
            path,
            settings,
        })
    }

    /// Include a settings replacement in the caller's release journal.
    pub(super) fn destination(&self) -> Option<&Path> {
        self.settings.as_ref().map(|_| self.path.as_path())
    }

    /// Publish the entry after its executable and verify what Claude will read.
    pub(super) fn publish(&self, command: &Value) -> io::Result<()> {
        if let Some(settings) = &self.settings {
            let mut bytes = serde_json::to_vec_pretty(settings)?;
            bytes.push(b'\n');
            atomic::write_keeping_permissions(&self.path, &bytes)?;
        }
        verify_at(&self.path, command)
    }
}
