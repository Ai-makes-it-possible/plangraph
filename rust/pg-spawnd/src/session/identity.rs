use super::{
    paths::{resolve, var},
    process::capture,
    role_of,
};
use regex::Regex;
use serde_json::Value;
use std::{
    io::Read,
    path::Path,
    process::Command,
    sync::LazyLock,
    thread,
    time::{Duration, Instant, UNIX_EPOCH},
};

static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").unwrap()
});
static SHORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"backgrounded\W+([0-9a-f]{8})\b").unwrap());
static JOB_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^backgrounded\W+([0-9a-f]{8})\b").unwrap());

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
    baseline: Option<&[String]>,
) -> Result<Option<String>, String> {
    let ready = baseline
        .map(|before| ReadyAcknowledgement::read(stdout, before))
        .transpose()?;
    let short = ready
        .as_ref()
        .map_or_else(|| background_job_id(stdout), |ack| ack.job);
    let config = var("CLAUDE_CONFIG_DIR").map_or_else(|| home.join(".claude"), Into::into);
    let job = short.map(|id| {
        config
            .join("jobs")
            .join(id.to_ascii_lowercase())
            .join("state.json")
    });
    let failed = || job.as_deref().and_then(startup_failure);
    if ready.is_none() {
        if let Some(detail) = failed() {
            return Err(detail);
        }
        if let Some(id) = UUID.find(stdout) {
            return Ok(Some(id.as_str().into()));
        }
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
        if let (Some(ack), Some(before)) = (&ready, baseline) {
            if let Some(id) = find_ready(&rows, ack, before, name, launched_ms, &cwd)? {
                if let Some(detail) = job
                    .as_deref()
                    .zip(short)
                    .and_then(|(path, short)| ready_failure(path, short, id, launched_ms, &cwd))
                {
                    return Err(detail);
                }
                return Ok(Some(id.to_ascii_lowercase()));
            }
        } else {
            if let Some(detail) = failed() {
                return Err(detail);
            }
            if let Some(id) = find(&rows, short, name, launched_ms, &cwd) {
                return Ok(Some(id.into()));
            }
        }
        if Instant::now() + wait >= deadline {
            return Ok(None);
        }
        thread::sleep(wait);
    }
}

/// Only dedicated acknowledgement lines name an identity for a ready launch.
struct ReadyAcknowledgement<'a> {
    job: Option<&'a str>,
    session: Option<&'a str>,
}

impl<'a> ReadyAcknowledgement<'a> {
    fn read(stdout: &'a str, baseline: &[String]) -> Result<Self, String> {
        let lines = || stdout.lines().map(str::trim);
        let mut jobs = lines().filter_map(|line| {
            let id = JOB_LINE.captures(line)?.get(1)?;
            (!line[id.end()..].starts_with('-')).then_some(id.as_str())
        });
        let job = jobs.next();
        if jobs.any(|other| job.is_some_and(|id| !id.eq_ignore_ascii_case(other))) {
            return Err("conflicting ready job acknowledgements".into());
        }
        let mut ids = lines().filter_map(acknowledged_session);
        let session = ids.next();
        if ids.next().is_some() {
            return Err("multiple ready session acknowledgements".into());
        }
        if let Some(id) = session.filter(|id| prelaunch(baseline, id)) {
            return Err(format!("launcher returned pre-existing session {id}"));
        }
        Ok(Self { job, session })
    }
}

fn acknowledged_session(line: &str) -> Option<&str> {
    let id = if let Some((label, id)) = line.split_once([':', '=']) {
        ["session", "session id", "session_id", "session-id"]
            .iter()
            .any(|want| label.trim().eq_ignore_ascii_case(want))
            .then_some(id.trim())?
    } else {
        line
    };
    super::request::valid_id(id).then_some(id)
}

fn prelaunch(baseline: &[String], id: &str) -> bool {
    baseline
        .iter()
        .any(|before| before.eq_ignore_ascii_case(id))
}

fn find_ready<'a>(
    rows: &'a [Value],
    ack: &ReadyAcknowledgement<'_>,
    baseline: &[String],
    name: &str,
    launched_ms: u128,
    cwd: &Path,
) -> Result<Option<&'a str>, String> {
    let observed_ms = super::storage::epoch_millis();
    let role = role_of(name);
    let mut matches = rows.iter().filter_map(|row| {
        let id = background_session(row, cwd)?;
        let started = row["startedAt"].as_f64()?;
        if !super::request::valid_id(id)
            || prelaunch(baseline, id)
            || !(launched_ms as f64..=observed_ms as f64).contains(&started)
            || !row["cwd"]
                .as_str()
                .is_some_and(|cwd| Path::new(cwd).is_absolute())
            || matches!(row["state"].as_str(), Some("done" | "failed" | "stopped"))
        {
            return None;
        }
        let matched = if let Some(job) = ack.job {
            job_matches(row, id, job)
        } else if let Some(explicit) = ack.session {
            id.eq_ignore_ascii_case(explicit)
        } else {
            row["name"] == name || row["name"] == role
        };
        matched.then_some(id)
    });
    let Some(id) = matches.next() else {
        return Ok(None);
    };
    if matches.any(|other| !id.eq_ignore_ascii_case(other)) {
        return Err("multiple fresh roster sessions match the ready launch".into());
    }
    if ack
        .session
        .is_some_and(|explicit| !explicit.eq_ignore_ascii_case(id))
    {
        return Err("ready job and session acknowledgements disagree".into());
    }
    Ok(Some(id))
}

fn job_matches(row: &Value, sid: &str, job: &str) -> bool {
    let named = row["jobId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .or_else(|| {
            row["id"]
                .as_str()
                .filter(|id| !id.is_empty() && !id.eq_ignore_ascii_case(sid))
        });
    named.map_or_else(
        || sid[..8].eq_ignore_ascii_case(job),
        |id| id.eq_ignore_ascii_case(job),
    )
}

/// Read a failed launch's diagnostic from its Claude job record.
fn startup_failure(path: &Path) -> Option<String> {
    failure_detail(&crate::record_file::read_json(path).ok()?)
}

/// A job file can confirm a startup failure of a matching roster session, but never supply its ID.
fn ready_failure(
    path: &Path,
    job: &str,
    id: &str,
    launched_ms: u128,
    cwd: &Path,
) -> Option<String> {
    let file = crate::record_file::open_record(path).ok()?;
    let info = file.metadata().ok()?;
    let modified = info
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis();
    if modified < launched_ms || info.len() > crate::record_file::MAX_RECORD_BYTES {
        return None;
    }
    let record: Value =
        serde_json::from_reader(file.take(crate::record_file::MAX_RECORD_BYTES)).ok()?;
    if record["sessionId"]
        .as_str()
        .is_some_and(|session| !session.eq_ignore_ascii_case(id))
        || record["jobId"]
            .as_str()
            .is_some_and(|recorded| !recorded.eq_ignore_ascii_case(job))
        || record["cwd"]
            .as_str()
            .is_some_and(|path| !in_checkout(Path::new(path), cwd))
    {
        return None;
    }
    failure_detail(&record)
}

fn failure_detail(record: &Value) -> Option<String> {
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

fn background_session<'a>(row: &'a Value, cwd: &Path) -> Option<&'a str> {
    let sid = row["sessionId"].as_str()?;
    let path = Path::new(row["cwd"].as_str().filter(|p| !p.is_empty())?);
    (row["kind"] == "background" && !sid.is_empty() && in_checkout(path, cwd)).then_some(sid)
}

fn in_checkout(path: &Path, cwd: &Path) -> bool {
    let path = resolve(path);
    let worktrees = cwd.join(".claude/worktrees");
    path == cwd || (path != worktrees && path.starts_with(worktrees))
}

fn find<'a>(
    rows: &'a [Value],
    short: Option<&str>,
    name: &str,
    launched_ms: u128,
    cwd: &Path,
) -> Option<&'a str> {
    let role = role_of(name);
    let candidates = rows
        .iter()
        .filter_map(|row| background_session(row, cwd).map(|sid| (row, sid)));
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
