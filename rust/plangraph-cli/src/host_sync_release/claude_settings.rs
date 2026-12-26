//! The release-owned message-route registration in user Claude settings.
use crate::atomic;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

const EVENT: &str = "PreToolUse";
const MATCHER: &str = "SendMessage";
const GUARDED: &str = r#"test -x "$1" || exit 1; exec "$1" message-route"#;
type Location = (usize, usize);

/// Use the host's standard Claude settings for both timer and interactive release commands.
fn settings_path(home: &Path) -> io::Result<PathBuf> {
    let path = home.join(".claude/settings.json");
    match path.canonicalize() {
        Ok(target) => Ok(target),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            atomic::regular(&path)?;
            Ok(path)
        }
        Err(error) => Err(error),
    }
}

/// Read bytes from a regular file so both publication and recovery can detect concurrent edits.
fn read(path: &Path) -> io::Result<Option<String>> {
    atomic::regular(path)?;
    match fs::read_to_string(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Parse settings without accepting malformed JSON as an empty document.
fn document(bytes: Option<&str>) -> io::Result<Value> {
    serde_json::from_str(bytes.unwrap_or("{}"))
        .map_err(|error| io::Error::other(format!("invalid Claude user settings: {error}")))
}

/// Match the route as an executable invocation in direct and guarded command forms.
fn route_invocation(command: &str) -> bool {
    let Some(words) = shlex::split(command) else {
        return false;
    };
    route_words(&words)
}

/// Recognize simple executable invocations through the wrappers used in user settings.
fn route_words(mut words: &[String]) -> bool {
    while let Some((program, args)) = words.split_first() {
        match Path::new(program)
            .file_name()
            .and_then(|name| name.to_str())
        {
            Some("pg-hook") => return args.first().is_some_and(|arg| arg == "message-route"),
            Some("exec") => words = args,
            Some("env") => {
                let args = wrapper_arguments(
                    args,
                    &["-", "-i", "--ignore-environment"],
                    &["-u", "--unset"],
                );
                let assignments = args
                    .iter()
                    .take_while(|word| {
                        word.split_once('=').is_some_and(|(key, _)| {
                            !key.is_empty()
                                && key
                                    .bytes()
                                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                        })
                    })
                    .count();
                words = &args[assignments..];
            }
            Some("timeout") => {
                let args = wrapper_arguments(
                    args,
                    &["--foreground", "--preserve-status", "--verbose", "-v"],
                    &["-k", "--kill-after", "-s", "--signal"],
                );
                words = args.get(1..).unwrap_or_default();
            }
            Some("sh" | "bash") => {
                let [flag, script, positional @ ..] = args else {
                    return false;
                };
                if !matches!(flag.as_str(), "-c" | "-lc" | "-cl") {
                    return false;
                }
                let Some(argv) = script.rsplit(';').next().and_then(shlex::split) else {
                    return false;
                };
                return (positional.len() >= 2
                    && matches!(argv.as_slice(), [exec, program, mode, ..]
                        if exec == "exec" && program == "$1" && mode == "message-route"))
                    || route_words(&argv);
            }
            _ => return false,
        }
    }
    false
}

/// Skip recognized wrapper options and their operands to find the wrapped command.
fn wrapper_arguments<'a>(mut args: &'a [String], flags: &[&str], values: &[&str]) -> &'a [String] {
    while let Some((arg, rest)) = args.split_first() {
        if arg == "--" {
            return rest;
        }
        if flags.contains(&arg.as_str())
            || arg
                .split_once('=')
                .is_some_and(|(key, _)| values.contains(&key))
        {
            args = rest;
        } else if values.contains(&arg.as_str()) {
            args = rest.get(1..).unwrap_or_default();
        } else {
            break;
        }
    }
    args
}

/// Find one SendMessage route and refuse duplicates, misplaced entries and malformed groups.
fn registration(settings: &Value) -> io::Result<Option<(Location, &Value)>> {
    let malformed = || io::Error::other("invalid Claude settings: expected structured hooks");
    let Some(hooks) = settings.as_object().ok_or_else(malformed)?.get("hooks") else {
        return Ok(None);
    };
    let mut route = None;
    for (event, groups) in hooks.as_object().ok_or_else(malformed)? {
        for (group_index, group) in groups.as_array().ok_or_else(malformed)?.iter().enumerate() {
            if group
                .get("matcher")
                .is_some_and(|matcher| !matcher.is_string())
            {
                return Err(malformed());
            }
            for (index, hook) in group["hooks"]
                .as_array()
                .ok_or_else(malformed)?
                .iter()
                .enumerate()
            {
                hook.as_object().ok_or_else(malformed)?;
                if hook["type"] != "command" {
                    continue;
                }
                let command = hook["command"].as_str().ok_or_else(malformed)?;
                if !route_invocation(command) {
                    continue;
                }
                if event != EVENT || group["matcher"] != MATCHER {
                    return Err(io::Error::other(
                        "incompatible Claude message-route registration",
                    ));
                }
                if route.replace(((group_index, index), hook)).is_some() {
                    return Err(io::Error::other(
                        "duplicate Claude message-route registration",
                    ));
                }
            }
        }
    }
    Ok(route)
}

/// Read the pinned exact command, requiring blocking behavior for a new candidate.
pub(super) fn pinned(settings: &str, blocking: bool) -> io::Result<Option<Value>> {
    let settings = document(Some(settings))?;
    match registration(&settings)? {
        None => Ok(None),
        Some((_, hook)) if !blocking || hook["onFailure"] == "block" => Ok(Some(hook.clone())),
        Some(_) => Err(io::Error::other(
            "candidate Claude message-route registration must block on SendMessage",
        )),
    }
}

/// Check the exact route in the host settings independently of the hook binary.
pub(super) fn verify(home: &Path, command: &Value) -> io::Result<()> {
    verify_at(&settings_path(home)?, command)
}

/// Read back the exact path used for installation.
fn verify_at(path: &Path, command: &Value) -> io::Result<()> {
    match registration(&document(read(path)?.as_deref())?)? {
        Some((_, hook)) if hook == command => Ok(()),
        Some(_) => Err(io::Error::other(
            "incompatible Claude message-route registration",
        )),
        None => Err(io::Error::other(format!(
            "missing Claude message-route registration in {}",
            path.display()
        ))),
    }
}

/// An exact candidate with only onFailure omitted is the documented manual form.
fn manual_registration(existing: &Value, command: &Value) -> bool {
    let guarded = command["command"]
        .as_str()
        .and_then(shlex::split)
        .is_some_and(|words| words.get(2).is_some_and(|script| script == GUARDED));
    let mut manual = command.clone();
    guarded
        && manual
            .as_object_mut()
            .expect("pinned command")
            .remove("onFailure")
            .is_some()
        && existing == &manual
}

/// Update a release-owned entry in place, or insert it among the existing sibling hooks.
fn merge(
    settings: &mut Value,
    command: &Value,
    previous: impl FnOnce() -> io::Result<Option<Value>>,
) -> io::Result<bool> {
    if let Some(((group, index), existing)) = registration(settings)? {
        if existing == command {
            return Ok(false);
        }
        if !manual_registration(existing, command) && previous()?.as_ref() != Some(existing) {
            return Err(io::Error::other(
                "incompatible Claude message-route registration",
            ));
        }
        settings["hooks"][EVENT][group]["hooks"][index] = command.clone();
    } else {
        let event = &mut settings["hooks"][EVENT];
        if event.is_null() {
            *event = json!([]);
        }
        let groups = event.as_array_mut().expect("validated hook event");
        if let Some(group) = groups.iter_mut().find(|group| group["matcher"] == MATCHER) {
            group["hooks"]
                .as_array_mut()
                .expect("validated hook group")
                .push(command.clone());
        } else {
            groups.push(json!({"matcher": MATCHER, "hooks": [command]}));
        }
    }
    Ok(true)
}

/// Serialize the candidate in the host settings format.
fn encode(settings: &Value) -> io::Result<String> {
    Ok(serde_json::to_string_pretty(settings)? + "\n")
}

/// Reject external changes detected after the merge and before the atomic rename.
fn unchanged(path: &Path, expected: Option<&str>) -> io::Result<()> {
    if read(path)?.as_deref() == expected {
        Ok(())
    } else {
        Err(io::Error::other(
            "Claude settings changed during release update; retry",
        ))
    }
}

/// Hold the settings lock through hook binary publication and settings readback.
pub(super) struct Update {
    _lock: File,
    path: PathBuf,
    before: Option<String>,
    after: Option<String>,
}

impl Update {
    /// Resolve symlinked dotfiles to their target and validate before publishing binaries.
    pub(super) fn prepare(
        home: &Path,
        command: &Value,
        previous: impl FnOnce() -> io::Result<Option<Value>>,
    ) -> io::Result<Self> {
        let path = settings_path(home)?;
        let parent = path.parent().expect("Claude settings parent");
        fs::create_dir_all(parent)?;
        let path = parent
            .canonicalize()?
            .join(path.file_name().expect("settings file"));
        let lock = atomic::lock(&path)?;
        let before = read(&path)?;
        let mut settings = document(before.as_deref())?;
        let after = if merge(&mut settings, command, previous)? {
            Some(encode(&settings)?)
        } else {
            None
        };
        Ok(Self {
            _lock: lock,
            path,
            before,
            after,
        })
    }

    /// Journal the planned edit after binary installation and publish it if the file is unchanged.
    pub(super) fn publish(
        &self,
        command: &Value,
        journal: impl FnOnce(Undo) -> io::Result<()>,
    ) -> io::Result<()> {
        if let Some(after) = &self.after {
            unchanged(&self.path, self.before.as_deref())?;
            journal(Undo {
                path: self.path.clone(),
                before: self.before.clone(),
                after: after.clone(),
                command: command.clone(),
            })?;
            atomic::write_keeping_permissions_checked(&self.path, after.as_bytes(), || {
                unchanged(&self.path, self.before.as_deref())
            })?;
        }
        verify_at(&self.path, command)
    }
}

/// Journal the settings edit separately so recovery can merge against subsequent user edits.
#[derive(Deserialize, Serialize)]
pub(in crate::host_sync::release) struct Undo {
    path: PathBuf,
    before: Option<String>,
    after: String,
    command: Value,
}

impl Undo {
    /// The resolved destination the older rollback journal must also capture.
    pub(in crate::host_sync::release) fn path(&self) -> &Path {
        &self.path
    }

    /// Require the legacy fallback to cover the exact original settings bytes or their absence.
    pub(in crate::host_sync::release) fn check_backup(
        &self,
        copy: Option<&Path>,
    ) -> io::Result<()> {
        let contents = copy.map(fs::read_to_string).transpose()?;
        if contents != self.before {
            return Err(io::Error::other(
                "Claude settings changed during release update; retry",
            ));
        }
        Ok(())
    }

    /// Restore exact original bytes when possible, or undo just the release's command.
    pub(in crate::host_sync::release) fn restore(&self) -> io::Result<()> {
        let _lock = atomic::lock(&self.path)?;
        let Some(current) = read(&self.path)? else {
            return Ok(());
        };
        if self.before.as_deref() == Some(&current) {
            return Ok(());
        }
        let restored = if current == self.after {
            self.before.clone()
        } else {
            let before = document(self.before.as_deref())?;
            let mut settings = document(Some(&current))?;
            let Some(((group, index), hook)) = registration(&settings)? else {
                return Ok(());
            };
            if hook != &self.command {
                return Ok(());
            }
            if let Some((_, prior)) = registration(&before)? {
                settings["hooks"][EVENT][group]["hooks"][index] = prior.clone();
            } else {
                remove_inserted(&mut settings, &before, group, index);
            }
            Some(encode(&settings)?)
        };
        if let Some(restored) = restored {
            atomic::write_keeping_permissions_checked(&self.path, restored.as_bytes(), || {
                unchanged(&self.path, Some(&current))
            })
        } else {
            unchanged(&self.path, Some(&current))?;
            fs::remove_file(&self.path)
        }
    }
}

/// Prune empty containers created by the release while preserving preexisting or edited groups.
fn remove_inserted(settings: &mut Value, before: &Value, group: usize, index: usize) {
    let groups = settings["hooks"][EVENT]
        .as_array_mut()
        .expect("registered event");
    groups[group]["hooks"]
        .as_array_mut()
        .expect("registered group")
        .remove(index);
    let had_group = before["hooks"][EVENT]
        .as_array()
        .is_some_and(|groups| groups.iter().any(|group| group["matcher"] == MATCHER));
    if !had_group && groups[group] == json!({"matcher": MATCHER, "hooks": []}) {
        groups.remove(group);
    }
    if groups.is_empty() && before["hooks"].get(EVENT).is_none() {
        settings["hooks"]
            .as_object_mut()
            .expect("registered hooks")
            .remove(EVENT);
    }
    if settings["hooks"] == json!({}) && before.get("hooks").is_none() {
        settings
            .as_object_mut()
            .expect("settings object")
            .remove("hooks");
    }
}
