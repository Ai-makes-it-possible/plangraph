//! Launch policy and hook registration for roles that compact before handover.

use super::{
    paths::{resolve, var, Paths},
    Request,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Limits {
    max_compactions: u64,
    max_age_s: u64,
    handoff_update_percent: u64,
    #[serde(skip_serializing)]
    state_file: Option<PathBuf>,
}

impl Default for Limits {
    /// The coordinating handover limits when a role opts in without overrides.
    fn default() -> Self {
        Self {
            max_compactions: 5,
            max_age_s: 86400,
            handoff_update_percent: 85,
            state_file: None,
        }
    }
}

impl Limits {
    /// Read one role's opt-in and reject malformed thresholds before launch.
    pub(super) fn select(
        policy: Option<&Value>,
        role: &str,
        worker: bool,
    ) -> Result<Option<Self>, String> {
        let Some(roles) = policy.and_then(|policy| policy.get("compacting_roles")) else {
            return Ok(None);
        };
        let roles = roles
            .as_object()
            .ok_or("compacting_roles must be an object")?;
        let Some(entry) = roles.get(role) else {
            return Ok(None);
        };
        let limits: Self = serde_json::from_value(entry.clone())
            .map_err(|error| format!("invalid compacting_roles entry for {role}: {error}"))?;
        if !worker || limits.max_compactions == 0 || limits.max_age_s == 0 {
            return Err(format!("compacting_roles entry for {role} requires worker_roles membership and positive limits"));
        }
        if !(1..100).contains(&limits.handoff_update_percent) {
            return Err(format!("compacting_roles entry for {role} requires handoff_update_percent between 1 and 99"));
        }
        Ok(Some(limits))
    }

    /// Prefer the caller's state file, then the saved launch's file, then the policy default.
    pub(super) fn state_file(&self, request: &Request) -> Option<PathBuf> {
        let supplied = request.args.option("state-file").or_else(|| {
            (request.spec["state_file_default"] != true)
                .then_some(request.spec["state_file"].as_str())
                .flatten()
        });
        let path = supplied.map(Path::new).or(self.state_file.as_deref())?;
        (!path.as_os_str().is_empty()).then(|| resolve(&Path::new(&request.args.cwd).join(path)))
    }
}

/// Locate the session override directory shared by the launcher and compaction hooks.
pub(super) fn guard_dir(paths: &Paths) -> PathBuf {
    var("CTX_GUARD_SESSION_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            var("XDG_STATE_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| paths.home.join(".local/state"))
                .join("claude-hooks/ctx-guard-session")
        })
}

/// Register contextual recovery and guard guidance in the session's Claude settings.
pub(super) fn register_hooks(doc: &mut Value, paths: &Paths) -> Result<(), String> {
    let hooks = &mut doc["hooks"];
    if hooks.is_null() {
        *hooks = json!({});
    }
    let hooks = hooks.as_object_mut().ok_or("invalid settings hooks")?;
    let guard_dir = resolve(&guard_dir(paths));
    let guard_dir = shlex::try_quote(
        guard_dir
            .to_str()
            .ok_or("non-UTF-8 context guard directory")?,
    )
    .map_err(|error| error.to_string())?;
    let command = format!(
        "sh -c 'if test -x \"$1\"; then exec \"$1\" session-compaction \"$2\"; fi; exec pg-hook session-compaction \"$2\"' _ \"$HOME/.local/share/plangraph/hooks/pg-hook\" {guard_dir}"
    );
    for (event, matcher) in [
        ("SessionStart", "compact"),
        ("PreCompact", ""),
        ("PostToolUse", ""),
    ] {
        let groups = hooks.entry(event).or_insert_with(|| json!([]));
        let groups = groups
            .as_array_mut()
            .ok_or_else(|| format!("invalid settings hooks for {event}"))?;
        groups.push(json!({"matcher": matcher, "hooks": [{
            "type": "command", "command": command, "timeout": 10, "onFailure": "continue"
        }]}));
    }
    Ok(())
}
