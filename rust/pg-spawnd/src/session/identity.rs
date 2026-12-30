use super::{
    paths::{resolve, var},
    process::capture,
    role_of,
};
use regex::Regex;
use serde_json::Value;
use std::{
    path::Path,
    process::Command,
    sync::LazyLock,
    thread,
    time::{Duration, Instant},
};

static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").unwrap()
});
static SHORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"backgrounded\W+([0-9a-f]{8})\b").unwrap());

/// Read the short job ID from Claude's background launch acknowledgement.
pub(super) fn background_job_id(stdout: &str) -> Option<&str> {
    SHORT.captures(stdout)?.get(1).map(|value| value.as_str())
}

/// Return Claude's last diagnostic for a launch that did not resolve a session.
pub(super) fn missing_session_detail<'a>(stdout: &'a str, stderr: &'a str) -> &'a str {
    stderr
        .lines()
        .rev()
        .chain(stdout.lines().rev())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Claude emitted no diagnostics")
}

/// Resolve the background job to a session, or return its terminal startup failure.
pub(super) fn session_id(
    stdout: &str,
    name: &str,
    launched_ms: u128,
    cwd: &str,
    home: &Path,
    require_job: bool,
) -> Result<Option<String>, String> {
    let short = background_job_id(stdout);
    let config = var("CLAUDE_CONFIG_DIR").map_or_else(|| home.join(".claude"), Into::into);
    let job = short.map(|id| config.join("jobs").join(id).join("state.json"));
    let failed = || job.as_deref().and_then(startup_failure);
    if let Some(detail) = failed() {
        return Err(detail);
    }
    if require_job && short.is_none() {
        let mut ids = stdout
            .lines()
            .map(str::trim)
            .filter(|id| super::request::valid_id(id));
        return Ok(ids
            .next()
            .filter(|_| ids.next().is_none())
            .map(str::to_owned));
    }
    if let Some(id) = UUID.find(stdout).filter(|_| !require_job) {
        return Ok(Some(id.as_str().into()));
    }
    let budget = var("FLEET_RESOLVE_BUDGET")
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s >= 0.0)
        .unwrap_or(15.0)
        .min(600.0);
    let deadline = Instant::now() + Duration::from_secs_f64(budget);
    let cwd = resolve(Path::new(cwd));
    let wait = Duration::from_millis(500);
    loop {
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .clamp(Duration::from_millis(100), Duration::from_secs(5));
        let rows = capture(
            Command::new("claude")
                .args(["agents", "--json"])
                .env_remove("FLEET_FORWARDED"),
            None,
            timeout,
        )
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| serde_json::from_slice::<Vec<Value>>(&out.stdout).ok())
        .unwrap_or_default();
        if let Some(detail) = failed() {
            return Err(detail);
        }
        if require_job {
            let session = job
                .as_deref()
                .and_then(|path| crate::record_file::read_json(path).ok())
                .and_then(|state| {
                    state["sessionId"]
                        .as_str()
                        .filter(|id| super::request::valid_id(id))
                        .map(str::to_owned)
                });
            if session.is_some() {
                return Ok(session);
            }
        }
        if let Some(id) = find(&rows, short, name, launched_ms, &cwd) {
            return Ok(Some(id.into()));
        }
        if Instant::now() + wait >= deadline {
            return Ok(None);
        }
        thread::sleep(wait);
    }
}

/// Read a failed launch's diagnostic from its Claude job record.
fn startup_failure(path: &Path) -> Option<String> {
    let record = crate::record_file::read_json(path).ok()?;
    (record["state"] == "failed").then(|| {
        record["detail"]
            .as_str()
            .and_then(|text| text.lines().find(|line| !line.trim().is_empty()))
            .map_or_else(
                || "Claude job failed".into(),
                |line| line.trim().chars().take(240).collect(),
            )
    })
}

fn find<'a>(
    rows: &'a [Value],
    short: Option<&str>,
    name: &str,
    launched_ms: u128,
    cwd: &Path,
) -> Option<&'a str> {
    let role = role_of(name);
    let candidates = rows.iter().filter_map(|row| {
        let sid = row["sessionId"].as_str()?;
        let path = resolve(Path::new(row["cwd"].as_str().filter(|p| !p.is_empty())?));
        let worktrees = cwd.join(".claude/worktrees");
        let matches = path == cwd || (path != worktrees && path.starts_with(worktrees));
        (row["kind"] == "background" && !sid.is_empty() && matches).then_some((row, sid))
    });
    let sid = if let Some(short) = short {
        candidates
            .filter(|(row, sid)| row["id"] == short || sid.starts_with(short))
            .map(|(_, sid)| sid)
            .next()
    } else {
        let mut newest = None;
        for (row, sid) in candidates.filter(|(row, _)| row["name"] == name || row["name"] == role) {
            let Some(start) = row["startedAt"]
                .as_f64()
                .filter(|t| *t >= launched_ms as f64 - 5000.0)
            else {
                continue;
            };
            if newest.is_none_or(|(time, _)| start > time) {
                newest = Some((start, sid));
            }
        }
        newest.map(|(_, sid)| sid)
    }?;
    (sid.len() == 36 && UUID.is_match(sid)).then_some(sid)
}
