//! Spare GitHub requests for the one client: a stored ETag turns an unchanged answer into a 304
//! (which GitHub does not count), a finished attempt is read once, and nothing is sent while the
//! limit is used up. An answer that cannot be read stays an error.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// How long a listing that needs more than one page is paged without probing its first page.
const LONG_SECS: i64 = 600;

/// One REST answer: the body of the first page and whether GitHub names a next page.
#[derive(Debug)]
pub(super) struct Reply {
    pub body: String,
    pub more: bool,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    etag: String,
    more: bool,
    body: String,
}

/// Where answers and the reset time live: `PG_GITHUB_CACHE`, else the user's cache folder.
pub(crate) fn dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("PG_GITHUB_CACHE") {
        return Some(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".cache/plangraph/github"))
}

pub(super) fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn key(path: &str) -> String {
    let digest = Sha256::digest(path.as_bytes());
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

fn read_entry(file: &Path) -> Option<Entry> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

fn store(dir: &Path, name: &str, entry: &Entry) {
    if std::fs::create_dir_all(dir).is_err() || entry.body.len() > (4 << 20) {
        return;
    }
    if let Ok(bytes) = serde_json::to_vec(entry) {
        let _ = crate::atomic::write(&dir.join(name), &bytes);
    }
}

/// Split `gh api -i` output into the status code, the headers and the body.
type Headers = Vec<(String, String)>;

fn split(raw: &str) -> Option<(u16, Headers, &str)> {
    let (head, body) = raw
        .split_once("\r\n\r\n")
        .or_else(|| raw.split_once("\n\n"))
        .unwrap_or((raw, ""));
    let mut lines = head.lines();
    let status = lines.next()?;
    if !status.starts_with("HTTP/") {
        return None;
    }
    let code = status.split_whitespace().nth(1)?.parse().ok()?;
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    Some((code, headers, body))
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn limited(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    text.contains("api rate limit") || text.contains("secondary rate limit")
}

/// Whether a finished answer can never change: a completed run attempt, its completed jobs and a
/// commit object.
fn immutable(path: &str, body: &str, more: bool) -> bool {
    let bare = path.split('?').next().unwrap_or(path);
    let segments: Vec<&str> = bare.split('/').collect();
    let numeric = |s: Option<&&str>| {
        s.is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    };
    if let Some(at) = segments.iter().position(|s| *s == "git") {
        if segments.get(at + 1) == Some(&"commits")
            && segments.get(at + 2).is_some_and(|sha| sha.len() == 40)
            && segments.len() == at + 3
        {
            return true;
        }
    }
    let Some(at) = segments.iter().position(|s| *s == "actions") else {
        return false;
    };
    if segments.get(at + 1) != Some(&"runs")
        || !numeric(segments.get(at + 2))
        || segments.get(at + 3) != Some(&"attempts")
        || !numeric(segments.get(at + 4))
    {
        return false;
    }
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    match &segments[at + 5..] {
        [] => value["status"] == "completed",
        ["jobs"] => {
            let jobs = value["jobs"].as_array();
            !more
                && jobs.is_some_and(|jobs| {
                    !jobs.is_empty()
                        && jobs.iter().all(|job| job["status"] == "completed")
                        && value["total_count"].as_u64() == Some(jobs.len() as u64)
                })
        }
        _ => false,
    }
}

enum Got {
    Fresh(Reply, Option<String>),
    Same,
    Limit,
    Failed,
}

fn read(output: &Output) -> Got {
    let raw = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    match split(&raw) {
        Some((304, ..)) => Got::Same,
        Some((200..=299, headers, body)) => Got::Fresh(
            Reply {
                body: body.to_owned(),
                more: header(&headers, "link").is_some_and(|link| link.contains("rel=\"next\"")),
            },
            header(&headers, "etag").map(str::to_owned),
        ),
        _ if limited(&raw) || limited(&stderr) => Got::Limit,
        _ => Got::Failed,
    }
}

type Run<'a> = dyn FnMut(&[&str]) -> Result<Output, String> + 'a;

/// The first page of `path`: from the cache when the answer cannot change or GitHub says 304,
/// else from the answer, which is stored with its ETag.
pub(super) fn fetch(dir: &Path, path: &str, now: i64, run: &mut Run<'_>) -> Result<Reply, String> {
    let name = key(path);
    if let Some(entry) = read_entry(&dir.join(format!("imm-{name}"))) {
        return Ok(Reply {
            body: entry.body,
            more: entry.more,
        });
    }
    let etag_file = format!("etag-{name}");
    let stored = read_entry(&dir.join(&etag_file)).filter(|entry| !entry.etag.is_empty());
    let attempts: &[bool] = if stored.is_some() {
        &[true, false]
    } else {
        &[false]
    };
    for conditional in attempts.iter().copied() {
        let tag = stored.as_ref().filter(|_| conditional);
        let condition = tag.map(|entry| format!("If-None-Match: {}", entry.etag));
        let mut args = vec!["api", "-i"];
        if let Some(condition) = &condition {
            args.extend(["-H", condition]);
        }
        args.push(path);
        match read(&run(&args)?) {
            Got::Fresh(reply, etag) => {
                let entry = Entry {
                    etag: etag.unwrap_or_default(),
                    more: reply.more,
                    body: reply.body.clone(),
                };
                if immutable(path, &reply.body, reply.more) {
                    store(dir, &format!("imm-{name}"), &entry);
                } else if !entry.etag.is_empty() {
                    store(dir, &etag_file, &entry);
                }
                return Ok(reply);
            }
            Got::Same => {
                if let Some(entry) = tag {
                    return Ok(Reply {
                        body: entry.body.clone(),
                        more: entry.more,
                    });
                }
                return Err("gh request failed (details suppressed)".into());
            }
            Got::Limit => return Err(note_limit(dir, now, run)),
            Got::Failed => {}
        }
    }
    Err("gh request failed (details suppressed)".into())
}

/// Whether the listing was seen to need several pages a short while ago.
pub(super) fn long_listing(dir: &Path, path: &str, now: i64) -> bool {
    std::fs::read_to_string(dir.join(format!("long-{}", key(path))))
        .ok()
        .and_then(|text| text.trim().parse::<i64>().ok())
        .is_some_and(|at| now - at < LONG_SECS)
}

pub(super) fn mark_long(dir: &Path, path: &str, now: i64) {
    if std::fs::create_dir_all(dir).is_ok() {
        let _ = crate::atomic::write(
            &dir.join(format!("long-{}", key(path))),
            now.to_string().as_bytes(),
        );
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Limit {
    core: i64,
    graphql: i64,
}

fn resumes(reset: i64) -> String {
    let at = chrono::DateTime::from_timestamp(reset, 0).map_or_else(
        || reset.to_string(),
        |at| at.format("%H:%M:%SZ").to_string(),
    );
    format!("GitHub request limit used up: no request is sent until {at} (the reset time GitHub states), then reads resume")
}

/// Ask the free `rate_limit` endpoint when the used-up pool resets and remember it.
fn note_limit(dir: &Path, now: i64, run: &mut Run<'_>) -> String {
    let answer = run(&["api", "rate_limit"])
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice::<Value>(&output.stdout).ok());
    let pool = |name: &str| {
        let pool = answer.as_ref()?.get("resources")?.get(name)?;
        (pool["remaining"].as_u64()? == 0).then(|| pool["reset"].as_i64())?
    };
    let (core, graphql) = (pool("core"), pool("graphql"));
    // Neither pool is empty (a secondary limit) or the answer is unreadable: wait one minute.
    let fallback = now + 60;
    let limit = Limit {
        core: core
            .or(if graphql.is_none() {
                Some(fallback)
            } else {
                None
            })
            .unwrap_or(0),
        graphql: graphql.unwrap_or(0),
    };
    if std::fs::create_dir_all(dir).is_ok() {
        if let Ok(bytes) = serde_json::to_vec(&limit) {
            let _ = crate::atomic::write(&dir.join("limit.json"), &bytes);
        }
    }
    resumes(limit.core.max(limit.graphql))
}

/// The refusal text when the stored reset time of the pool this call needs is still ahead.
pub(super) fn blocked(dir: &Path, now: i64, graphql: bool) -> Option<String> {
    let limit: Limit = serde_json::from_slice(&std::fs::read(dir.join("limit.json")).ok()?).ok()?;
    let reset = if graphql { limit.graphql } else { limit.core };
    (reset > now).then(|| resumes(reset))
}

/// Refuse a `gh` call while the stored reset time is ahead; the free `rate_limit` read stays open.
pub(super) fn gate(command: &Command) -> Option<String> {
    let args: Vec<_> = command.get_args().map(|a| a.to_string_lossy()).collect();
    if args.iter().any(|a| a == "rate_limit") {
        return None;
    }
    blocked(&dir()?, now(), args.iter().any(|a| a == "graphql"))
}

/// The clear refusal for a failed `gh` call that GitHub answered with its request limit.
pub(super) fn refusal(output: &Output, run: &mut Run<'_>) -> Option<String> {
    if !limited(&String::from_utf8_lossy(&output.stderr)) {
        return None;
    }
    Some(note_limit(&dir()?, now(), run))
}

#[cfg(test)]
#[path = "github_budget_tests.rs"]
mod tests;
