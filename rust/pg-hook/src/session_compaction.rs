use pg_worker_core::{
    lockfile::{lock_private, LockError},
    run::record_io::{append_private, atomic_write_private_in_existing_dir, ensure_private_dir},
    turn_budget::safe_name,
};
use serde_json::{json, Value};
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, &'static str>;

struct Policy {
    max_compactions: u64,
    max_age_s: u64,
    orders: PathBuf,
}

/// Run an advisory hook with one redacted diagnostic on operational errors.
pub(super) fn run(args: &[OsString], input: impl Read, output: impl Write) -> io::Result<i32> {
    apply(args, input, output)
        .map(|()| 0)
        .map_err(|reason| io::Error::other(format!("session-compaction: {reason}")))
}

/// Read only the matching role entry and validate its optional settings.
fn policy(path: &Path, role: &str) -> Result<Option<Policy>> {
    let value: Value = fs::metadata(path)
        .ok()
        .filter(|meta| meta.is_file())
        .and_then(|_| fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let Some(entry) = value["compacting_roles"].get(role) else {
        return Ok(None);
    };
    let invalid = "invalid role policy";
    let entry = entry.as_object().ok_or(invalid)?;
    let limit = |key, default| match entry.get(key) {
        None => Ok(default),
        Some(value) => value.as_u64().filter(|&number| number > 0).ok_or(invalid),
    };
    let orders = match entry.get("orders") {
        Some(value) => PathBuf::from(
            value
                .as_str()
                .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
                .ok_or(invalid)?,
        ),
        None if safe_name(role) => home()?.join(".local/share/plangraph/handoffs").join(role),
        None => return Err(invalid),
    };
    Ok(Some(Policy {
        max_compactions: limit("max_compactions", 5)?,
        max_age_s: limit("max_age_s", 86_400)?,
        orders: std::path::absolute(orders).map_err(|_| invalid)?,
    }))
}

/// Read the home directory without including private paths in diagnostics.
fn home() -> Result<PathBuf> {
    env::var_os("HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .ok_or("HOME unavailable")
}

/// Return a private session directory under the host's state root.
fn session_dir(session: &str) -> Result<PathBuf> {
    let root = match env::var_os("XDG_STATE_HOME").filter(|path| !path.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => home()?.join(".local/state"),
    };
    let dir = root.join("claude-hooks/session-compaction").join(session);
    ensure_private_dir(&dir).map_err(|_| "cannot create session state")?;
    let meta = fs::symlink_metadata(&dir).map_err(|_| "cannot inspect session state")?;
    let private = meta.is_dir();
    #[cfg(unix)]
    let private =
        private && std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o777 == 0o700;
    private
        .then_some(dir)
        .ok_or("session state must be a private directory")
}

/// Read an optional regular state file without following a leaf symlink.
fn state(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => fs::read_to_string(path)
            .map(Some)
            .map_err(|_| "cannot read session state"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        _ => Err("invalid session state file"),
    }
}

/// Read the host clock in whole Unix seconds.
fn unix_seconds() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|age| age.as_secs())
        .map_err(|_| "invalid system clock")
}

/// Decode an optional Unix timestamp without printing its contents.
fn timestamp(path: &Path) -> Result<Option<u64>> {
    state(path)?
        .map(|text| text.trim().parse().map_err(|_| "invalid session timestamp"))
        .transpose()
}

/// Publish a complete, private timestamp once, including when first events race.
fn started(dir: &Path, now: u64) -> Result<u64> {
    let path = dir.join("started");
    if let Some(time) = timestamp(&path)? {
        return Ok(time);
    }
    let failed = "cannot initialize session start";
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|_| failed)?;
    writeln!(temp, "{now}").map_err(|_| failed)?;
    match temp.persist_noclobber(&path) {
        Ok(_) => Ok(now),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            timestamp(&path)?.ok_or(failed)
        }
        Err(_) => Err(failed),
    }
}

/// Resolve and quote the guard script itself, following the guard's ready path rule.
fn ready_command() -> Result<String> {
    let guard = Path::new("tools/hooks/context_guard.py")
        .canonicalize()
        .map_err(|_| "cannot resolve context guard script")?;
    let guard = guard
        .to_str()
        .filter(|path| !path.chars().any(char::is_control))
        .ok_or("invalid context guard path")?;
    let quoted = shlex::try_quote(guard).map_err(|_| "cannot quote context guard path")?;
    Ok(format!("python3 {quoted} ready <handoff-path>"))
}

/// Write Claude's event-specific context and detect a failed delivery.
fn emit(mut output: impl Write, event: &str, context: &str) -> Result<()> {
    let envelope =
        json!({"hookSpecificOutput": {"hookEventName": event, "additionalContext": context}});
    writeln!(output, "{envelope}")
        .and_then(|()| output.flush())
        .map_err(|_| "cannot emit context")
}

/// Count qualifying compactions and deliver the highest-priority advisory.
fn apply(args: &[OsString], input: impl Read, output: impl Write) -> Result<()> {
    let path = match args {
        [flag, path] if flag == "--policy" && !path.is_empty() => Path::new(path),
        _ => return Err("usage: pg-hook session-compaction --policy FILE"),
    };
    let role = env::var("FLEET_SESSION_NAME").unwrap_or_default();
    if role.is_empty() {
        return Ok(());
    }
    let event: Value = serde_json::from_reader(input).map_err(|_| "invalid hook input")?;
    if event.get("agent_id").is_some() {
        return Ok(());
    }
    let kind = event["hook_event_name"].as_str().unwrap_or_default();
    let compact = kind == "SessionStart" && event["source"] == "compact";
    if !compact && kind != "PostToolUse" {
        return Ok(());
    }
    let Some(session) = event["session_id"].as_str().filter(|id| safe_name(id)) else {
        return Ok(());
    };
    let Some(policy) = policy(path, &role)? else {
        return Ok(());
    };
    let now = unix_seconds()?;
    let dir = session_dir(session)?;
    let age = now.saturating_sub(started(&dir, now)?);
    let journal = dir.join("compactions");
    let previous = state(&journal)?;
    let rows = if compact {
        // A one-byte O_APPEND write is one complete record, even with concurrent writers.
        append_private(&journal, b"\n").map_err(|_| "cannot append compaction")?;
        state(&journal)?
    } else {
        previous
    };
    let count = rows.map_or(0, |text| text.lines().count() as u64);
    let max = policy.max_compactions;
    let refresh = format!("This was compaction {count} of {max}. Read your current orders again before you go on: the newest handoff and state.md in {}, and your brief.", policy.orders.display());
    let reason = if count >= max {
        format!("compactions {count} >= {max}")
    } else if age >= policy.max_age_s {
        format!("age {age}s >= {}s", policy.max_age_s)
    } else {
        return if compact {
            emit(output, kind, &refresh)
        } else {
            Ok(())
        };
    };
    order(output, kind, compact, &dir, &refresh, &reason)
}

/// Serialize order delivery and its cooldown without locking compaction appends.
fn order(
    output: impl Write,
    kind: &str,
    compact: bool,
    dir: &Path,
    refresh: &str,
    reason: &str,
) -> Result<()> {
    let _guard = match lock_private(&dir.join("order.lock"), Duration::from_millis(250)) {
        Ok(guard) => guard,
        Err(LockError::Timeout) if !compact => return Ok(()),
        Err(_) => return Err("cannot lock handoff order state"),
    };
    let now = unix_seconds()?;
    let told = dir.join("told");
    if !compact && timestamp(&told)?.is_some_and(|last| now.saturating_sub(last) < 3600) {
        return Ok(());
    }
    let ready = ready_command()?;
    let prefix = if compact {
        format!("{refresh} ")
    } else {
        String::new()
    };
    emit(output, kind, &format!("{prefix}HANDOFF-NOW {reason}: at the next natural stop, use the fleet-handoff skill, write your handoff to your private handoff path, run handoff-check, then run `{ready}` (and SendMessage RECYCLE-READY <path> to your parent if your brief says so)."))?;
    atomic_write_private_in_existing_dir(&told, now.to_string().as_bytes())
        .map_err(|_| "cannot record handoff order")
}
