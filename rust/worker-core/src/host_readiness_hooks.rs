//! File-scoped trust checks for hooks loaded by Codex.
use std::{fs, io, path::Path};

/// Verify every configured handler using the user's Codex trust record or the host's command list.
/// Codex itself checks the hash and skips a handler whose content changed.
fn hook_events_trusted(
    events: &serde_json::Map<String, serde_json::Value>,
    file: &Path,
    configured_file: &Path,
    state: Option<&toml::Value>,
    allowed: &[String],
) -> bool {
    let native_file = crate::workspace_launch::git_worktree_path(file);
    events.iter().all(|(event, groups)| {
        let mut name = String::new();
        for c in event.chars() {
            if c.is_ascii_uppercase() && !name.is_empty() {
                name.push('_');
            }
            name.push(c.to_ascii_lowercase());
        }
        groups.as_array().is_some_and(|groups| {
            groups.iter().enumerate().all(|(g, group)| {
                group["hooks"].as_array().is_some_and(|hooks| {
                    !hooks.is_empty()
                        && hooks.iter().enumerate().all(|(h, hook)| {
                            let suffix = format!(":{name}:{g}:{h}");
                            state.and_then(toml::Value::as_table).is_some_and(|state| {
                                state.iter().any(|(key, entry)| {
                                    key.strip_suffix(&suffix).is_some_and(|path| {
                                        [file, configured_file, native_file.as_path()]
                                            .contains(&Path::new(path))
                                    }) && entry
                                        .get("trusted_hash")
                                        .and_then(toml::Value::as_str)
                                        .is_some_and(|hash| !hash.is_empty())
                                })
                            }) || (hook["type"].as_str() == Some("command")
                                && hook["command"].as_str().is_some_and(|command| {
                                    allowed.iter().any(|entry| entry == command)
                                }))
                        })
                })
            })
        })
    })
}

/// Check both hook formats and accept trust records for the configured or canonical file path.
pub(super) fn hook_source_trusted(
    config_path: &Path,
    configured_path: &Path,
    config: Option<&toml::Value>,
    state: Option<&toml::Value>,
    allowed: &[String],
) -> bool {
    if let Some(hooks) = config.and_then(|config| config.get("hooks")) {
        let Ok(serde_json::Value::Object(mut events)) = serde_json::to_value(hooks) else {
            return false;
        };
        events.remove("state");
        if !hook_events_trusted(&events, config_path, configured_path, state, allowed) {
            return false;
        }
    }
    let file = config_path.with_file_name("hooks.json");
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) => return e.kind() == io::ErrorKind::NotFound,
    };
    let hooks: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    hooks["hooks"].as_object().is_some_and(|events| {
        hook_events_trusted(
            events,
            &file,
            &configured_path.with_file_name("hooks.json"),
            state,
            allowed,
        )
    })
}
