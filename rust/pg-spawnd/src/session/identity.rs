use super::{
    paths::{resolve, var},
    process::capture,
    restart::ready::PeerProof,
    role_of,
};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    path::Path,
    process::Command,
    sync::LazyLock,
    thread,
    time::{Duration, Instant},
};

mod job_state;
use job_state::{startup_failure, JobState};

static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").unwrap()
});
static SHORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"backgrounded\W+([0-9a-f]{8})\b").unwrap());
static JOB_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^backgrounded\W+([0-9a-f]{8})\b").unwrap());

pub(super) struct Resolved {
    pub id: String,
    pub job: String,
}

impl Resolved {
    /// Keep the verified job identifier when it differs from the session prefix.
    pub(super) fn new(id: &str, job: Option<&str>) -> Self {
        Self {
            id: id.to_ascii_lowercase(),
            job: job.unwrap_or(&id[..8]).to_ascii_lowercase(),
        }
    }
}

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
    proof: Option<&PeerProof>,
) -> Result<Option<Resolved>, String> {
    let baseline = proof.map(|proof| &proof.sessions);
    let diagnostic_floor = proof
        .and_then(|proof| proof.diagnostic_floor_ms)
        .map_or(launched_ms, |floor| floor.min(launched_ms));
    let ready = baseline
        .map(|before| ReadyAcknowledgement::read(stdout, before))
        .transpose()?;
    let short = ready
        .as_ref()
        .map_or_else(|| background_job_id(stdout), |ack| ack.job);
    let config = var("CLAUDE_CONFIG_DIR").map_or_else(|| home.join(".claude"), Into::into);
    let job = short.map(|id| job_state::path(&config, id));
    let failed = || job.as_deref().and_then(startup_failure);
    if ready.is_none() {
        if let Some(detail) = failed() {
            return Err(detail);
        }
        if let Some(id) = UUID.find(stdout) {
            return Ok(Some(Resolved::new(id.as_str(), None)));
        }
    }
    let budget = resolve_budget(
        ready
            .as_ref()
            .is_some_and(|ack| ack.job.is_some() || ack.session.is_some()),
    );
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
            let state = job
                .as_deref()
                .and_then(|path| JobState::read(path, diagnostic_floor));
            let proves_start = |job_id: &str, id: &str| {
                if short.is_some() {
                    state
                        .as_ref()
                        .is_some_and(|state| state.proves_start(job_id, id, &cwd))
                } else {
                    JobState::read(&job_state::path(&config, job_id), diagnostic_floor)
                        .is_some_and(|state| state.proves_start(job_id, id, &cwd))
                }
            };
            let found = find_ready(&rows, ack, before, name, launched_ms, &cwd, proves_start)?;
            if let Some(detail) = state.as_ref().zip(short).and_then(|(state, short)| {
                let expected = found
                    .as_ref()
                    .map(|found| found.id.as_str())
                    .or(ack.session);
                state.failure(short, expected, before, &cwd)
            }) {
                return Err(detail);
            }
            if found.is_some() {
                return Ok(found);
            }
        } else {
            if let Some(detail) = failed() {
                return Err(detail);
            }
            if let Some(id) = find(&rows, short, name, launched_ms, &cwd) {
                return Ok(Some(Resolved::new(id, None)));
            }
        }
        if Instant::now() + wait >= deadline {
            return Ok(None);
        }
        thread::sleep(wait);
    }
}

/// An acknowledged ready launch has the same identity window as launch confirmation.
pub(super) fn resolve_budget(acknowledged: bool) -> f64 {
    var("FLEET_RESOLVE_BUDGET")
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s >= 0.0)
        .unwrap_or(if acknowledged {
            super::restart::lifecycle::CONFIRM_S
        } else {
            15.0
        })
        .min(600.0)
}

/// Only dedicated acknowledgement lines name an identity for a ready launch.
struct ReadyAcknowledgement<'a> {
    job: Option<&'a str>,
    session: Option<&'a str>,
}

impl<'a> ReadyAcknowledgement<'a> {
    fn read(stdout: &'a str, baseline: &BTreeSet<String>) -> Result<Self, String> {
        let mut jobs = ready_jobs(stdout);
        let job = jobs.next();
        if jobs.any(|other| job.is_some_and(|id| !id.eq_ignore_ascii_case(other))) {
            return Err("conflicting ready job acknowledgements".into());
        }
        let mut ids = stdout
            .lines()
            .map(str::trim)
            .filter_map(acknowledged_session);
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

/// Daemon job or session acknowledgements can describe a launch that has not listed yet.
pub(super) fn ready_acknowledged(stdout: &str) -> bool {
    ready_jobs(stdout).next().is_some()
        || stdout
            .lines()
            .map(str::trim)
            .any(|line| acknowledged_session(line).is_some())
}

/// Read only dedicated daemon job acknowledgement lines.
fn ready_jobs(stdout: &str) -> impl Iterator<Item = &str> {
    stdout.lines().map(str::trim).filter_map(|line| {
        let id = JOB_LINE.captures(line)?.get(1)?;
        (!line[id.end()..].starts_with('-')).then_some(id.as_str())
    })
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

fn prelaunch(baseline: &BTreeSet<String>, id: &str) -> bool {
    baseline.contains(&id.to_ascii_lowercase())
}

/// Match one acknowledged or reserved identity with fresh launch evidence.
fn find_ready(
    rows: &[Value],
    ack: &ReadyAcknowledgement<'_>,
    baseline: &BTreeSet<String>,
    name: &str,
    launched_ms: u128,
    cwd: &Path,
    proves_start: impl Fn(&str, &str) -> bool,
) -> Result<Option<Resolved>, String> {
    let observed_ms = super::storage::epoch_millis();
    let mut matches = rows.iter().filter_map(|row| {
        let id = background_session(row, cwd)?;
        if !super::request::valid_id(id)
            || prelaunch(baseline, id)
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
            row["name"] == name
        };
        if !matched {
            return None;
        }
        let job = ack.job.or_else(|| {
            named_job(row, id)
                .filter(|job| job.len() == 8 && job.bytes().all(|byte| byte.is_ascii_hexdigit()))
        });
        let fresh = match row.get("startedAt") {
            Some(start) if !start.is_null() => start
                .as_f64()
                .is_some_and(|ms| (launched_ms as f64..=observed_ms as f64).contains(&ms)),
            _ => {
                (ack.job.is_some() || ack.session.is_some())
                    && job.is_some_and(|job| proves_start(job, id))
            }
        };
        fresh.then(|| Resolved::new(id, job))
    });
    let Some(found) = matches.next() else {
        return Ok(None);
    };
    if matches.any(|other| other.id != found.id || other.job != found.job) {
        return Err("multiple fresh roster sessions match the ready launch".into());
    }
    if ack
        .session
        .is_some_and(|explicit| !explicit.eq_ignore_ascii_case(&found.id))
    {
        return Err("ready job and session acknowledgements disagree".into());
    }
    Ok(Some(found))
}

fn job_matches(row: &Value, sid: &str, job: &str) -> bool {
    named_job(row, sid)
        .unwrap_or(&sid[..8])
        .eq_ignore_ascii_case(job)
}

/// Prefer the daemon job field, or the roster ID when it is distinct from the session ID.
fn named_job<'a>(row: &'a Value, sid: &str) -> Option<&'a str> {
    row["jobId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .or_else(|| {
            row["id"]
                .as_str()
                .filter(|id| !id.is_empty() && !id.eq_ignore_ascii_case(sid))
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
