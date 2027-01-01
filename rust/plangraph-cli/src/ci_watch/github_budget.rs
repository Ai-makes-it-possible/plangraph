//! Spare GitHub requests for the one client: a stored ETag turns an unchanged answer into a 304
//! (which GitHub does not count), a finished attempt is read once, and nothing is sent while the
//! limit is used up. An answer that cannot be read stays an error.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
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

/// The credential a request runs with: the caller's token, else the first token variable, else
/// the GitHub CLI's own login (named by its folder and the size and time of its hosts file).
fn login(token: Option<&str>) -> String {
    let named = |key: &str| std::env::var(key).ok().filter(|value| !value.is_empty());
    if let Some(token) = token.map(str::to_owned).or_else(|| {
        [
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GH_ENTERPRISE_TOKEN",
            "GITHUB_ENTERPRISE_TOKEN",
        ]
        .iter()
        .find_map(|key| named(key))
    }) {
        return format!("token:{token}");
    }
    let config = std::env::var_os("GH_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config/gh")))
        .unwrap_or_default();
    let hosts = std::fs::metadata(config.join("hosts.yml")).ok();
    let stamp = hosts.map(|meta| {
        let modified = meta
            .modified()
            .ok()
            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
        (meta.len(), modified.map_or(0, |at| at.as_secs()))
    });
    format!("cli:{}:{stamp:?}", config.display())
}

/// Where answers and the reset times of one forge and login live: `PG_GITHUB_CACHE`, else the
/// user's cache folder, then a folder named by a one-way digest of forge and credential (the
/// credential itself is never written).
pub(crate) fn scoped_dir(token: Option<&str>) -> Option<PathBuf> {
    let base = match std::env::var_os("PG_GITHUB_CACHE") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".cache/plangraph/github"),
    };
    let host = std::env::var("GH_HOST").unwrap_or_else(|_| "github.com".into());
    let digest = Sha256::digest(format!("plangraph-github-scope\0{host}\0{}", login(token)));
    Some(
        base.join(
            digest
                .iter()
                .take(8)
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
        ),
    )
}

pub(crate) fn dir() -> Option<PathBuf> {
    scoped_dir(None)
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

static READ_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A previewing run reads through the cache but writes nothing into it.
pub(super) fn set_read_only() {
    READ_ONLY.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn read_only() -> bool {
    READ_ONLY.load(std::sync::atomic::Ordering::Relaxed)
}

/// Most files one folder keeps; the oldest go first when a store passes it.
const MAX_FILES: usize = 1500;

fn evict(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    // Only answer files count: the reset times live in their own folder and are never evicted.
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            meta.is_file().then_some(())?;
            Some((meta.modified().ok()?, entry.path()))
        })
        .collect();
    if files.len() <= MAX_FILES {
        return;
    }
    files.sort();
    for (_, path) in files.into_iter().take(MAX_FILES / 3) {
        let _ = std::fs::remove_file(path);
    }
}

fn store(dir: &Path, name: &str, entry: &Entry) {
    if read_only() || std::fs::create_dir_all(dir).is_err() || entry.body.len() > (4 << 20) {
        return;
    }
    if let Ok(bytes) = serde_json::to_vec(entry) {
        let _ = crate::atomic::write(&dir.join(name), &bytes);
        evict(dir);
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

/// Whether a finished answer can never change: a completed run attempt and a commit object that
/// parses and names its own id and tree. The jobs of an attempt are kept by the validated
/// inventory store (`github_answers`), not here.
fn immutable(path: &str, body: &str) -> bool {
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
            let commit = serde_json::from_str::<Value>(body).ok();
            return commit.is_some_and(|commit| {
                commit["sha"].as_str() == segments.get(at + 2).copied()
                    && commit["tree"]["sha"].is_string()
            });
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
    segments[at + 5..].is_empty() && value["status"] == "completed"
}

/// Whether a stored listing filled its page, so that a next page cannot be ruled out.
fn saturated(path: &str, body: &str) -> bool {
    let per_page = path
        .split(['?', '&'])
        .find_map(|part| part.strip_prefix("per_page=")?.parse::<usize>().ok())
        .unwrap_or(30);
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    let rows = |list: &Value| list.as_array().map(Vec::len);
    match &value {
        Value::Array(list) => list.len() >= per_page,
        Value::Object(fields) => {
            let total = fields.get("total_count").and_then(Value::as_u64);
            fields
                .values()
                .filter_map(rows)
                .any(|len| len >= per_page || total.is_some_and(|total| total as usize > len))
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
    if output.status.success() && split(&raw).is_none() {
        // An answer without headers (a stand-in client) is a plain body that cannot be stored.
        return Got::Fresh(
            Reply {
                body: raw.into_owned(),
                more: false,
            },
            None,
        );
    }
    match split(&raw) {
        Some((304, ..)) => Got::Same,
        // A dropped response after the headers leaves a 2xx line and a failed exit: no answer.
        Some((200..=299, ..)) if !output.status.success() => Got::Failed,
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
                if immutable(path, &reply.body) {
                    store(dir, &format!("imm-{name}"), &entry);
                } else if !entry.etag.is_empty() {
                    store(dir, &etag_file, &entry);
                }
                return Ok(reply);
            }
            Got::Same => {
                if let Some(entry) = tag {
                    // An unchanged answer that can never change again is final from now on.
                    if immutable(path, &entry.body) {
                        let kept = Entry {
                            etag: entry.etag.clone(),
                            more: entry.more,
                            body: entry.body.clone(),
                        };
                        store(dir, &format!("imm-{name}"), &kept);
                    }
                    // A full page proves no last page: a 304 does not say a next page stayed away.
                    return Ok(Reply {
                        body: entry.body.clone(),
                        more: entry.more || saturated(path, &entry.body),
                    });
                }
                return Err("gh request failed (details suppressed)".into());
            }
            Got::Limit => return Err(note_limit(dir, now, run, false)),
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
    if !read_only() && std::fs::create_dir_all(dir).is_ok() {
        let _ = crate::atomic::write(
            &dir.join(format!("long-{}", key(path))),
            now.to_string().as_bytes(),
        );
        evict(dir);
    }
}

/// The reset times this process has seen, so a refusal holds while the cache cannot be written
/// (a preview run, a full disk). Keyed by folder and pool.
static PAUSED: std::sync::Mutex<BTreeMap<(PathBuf, bool), i64>> =
    std::sync::Mutex::new(BTreeMap::new());

/// One file per pool, in a folder of their own: one pool's refusal never rewrites the other's reset
/// time, and the eviction of answers never reaches them.
fn pool_file(dir: &Path, graphql: bool) -> PathBuf {
    dir.join("limits")
        .join(if graphql { "graphql" } else { "core" })
}

fn reset_of(dir: &Path, graphql: bool) -> i64 {
    let stored = std::fs::read_to_string(pool_file(dir, graphql))
        .ok()
        .and_then(|text| text.trim().parse::<i64>().ok())
        .unwrap_or(0);
    let held = PAUSED
        .lock()
        .ok()
        .and_then(|paused| paused.get(&(dir.to_path_buf(), graphql)).copied())
        .unwrap_or(0);
    stored.max(held)
}

fn pause(dir: &Path, graphql: bool, reset: i64) {
    if let Ok(mut paused) = PAUSED.lock() {
        let held = paused.entry((dir.to_path_buf(), graphql)).or_insert(0);
        *held = (*held).max(reset);
    }
    let file = pool_file(dir, graphql);
    if !read_only()
        && file
            .parent()
            .is_some_and(|d| std::fs::create_dir_all(d).is_ok())
    {
        let _ = crate::atomic::write(
            &file,
            reset.max(reset_of(dir, graphql)).to_string().as_bytes(),
        );
    }
}

fn resumes(reset: i64) -> String {
    let at = chrono::DateTime::from_timestamp(reset, 0).map_or_else(
        || reset.to_string(),
        |at| at.format("%H:%M:%SZ").to_string(),
    );
    format!("GitHub request limit used up: no request is sent until {at} (the reset time GitHub states), then reads resume")
}

/// Ask the free `rate_limit` endpoint when the used-up pool resets and remember it. Only the pool
/// that was refused changes when GitHub names no empty pool (a secondary limit waits a minute);
/// the other pool keeps its stored reset.
fn note_limit(dir: &Path, now: i64, run: &mut Run<'_>, graphql: bool) -> String {
    let answer = run(&["api", "rate_limit"])
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice::<Value>(&output.stdout).ok());
    let pool = |name: &str| {
        let pool = answer.as_ref()?.get("resources")?.get(name)?;
        (pool["remaining"].as_u64()? == 0).then(|| pool["reset"].as_i64())?
    };
    let fallback = now + 60;
    // The refused pool always gets a reset ahead of now (a minute when GitHub names none); the
    // other pool is only set when GitHub names it empty.
    if let Some(reset) = pool("core").or((!graphql).then_some(fallback)) {
        pause(dir, false, reset);
    }
    if let Some(reset) = pool("graphql").or(graphql.then_some(fallback)) {
        pause(dir, true, reset);
    }
    resumes(reset_of(dir, graphql))
}

/// The refusal text when the stored reset time of the pool this call needs is still ahead.
pub(super) fn blocked(dir: &Path, now: i64, graphql: bool) -> Option<String> {
    let reset = reset_of(dir, graphql);
    (reset > now).then(|| resumes(reset))
}

/// The token a command was given for itself, when it sets one.
fn own_token(command: &Command) -> Option<String> {
    command
        .get_envs()
        .find(|(key, _)| *key == "GH_TOKEN")
        .and_then(|(_, value)| value.map(|value| value.to_string_lossy().into_owned()))
}

/// Refuse a `gh` call while the stored reset time is ahead; the free `rate_limit` read stays open.
pub(super) fn gate(command: &Command) -> Option<String> {
    let args: Vec<_> = command.get_args().map(|a| a.to_string_lossy()).collect();
    if args.iter().any(|a| a == "rate_limit") {
        return None;
    }
    blocked(
        &scoped_dir(own_token(command).as_deref())?,
        now(),
        args.iter().any(|a| a == "graphql"),
    )
}

/// The clear refusal for a failed `gh` call that GitHub answered with its request limit. `run` is
/// the caller's bounded executor for the free `rate_limit` read.
pub(super) fn refusal(
    output: &Output,
    graphql: bool,
    token: Option<&str>,
    run: &mut Run<'_>,
) -> Option<String> {
    refusal_in(&scoped_dir(token)?, output, graphql, run)
}

fn refusal_in(dir: &Path, output: &Output, graphql: bool, run: &mut Run<'_>) -> Option<String> {
    if !limited(&String::from_utf8_lossy(&output.stderr))
        && !limited(&String::from_utf8_lossy(&output.stdout))
    {
        return None;
    }
    Some(note_limit(dir, now(), run, graphql))
}

/// The refusal for a GraphQL answer whose `errors` name the request limit.
pub(super) fn graphql_refusal(
    reply: &Value,
    token: Option<&str>,
    run: &mut Run<'_>,
) -> Option<String> {
    if !names_limit(reply) {
        return None;
    }
    Some(note_limit(&scoped_dir(token)?, now(), run, true))
}

/// Whether a GraphQL answer's `errors` name the request limit.
fn names_limit(reply: &Value) -> bool {
    reply["errors"].as_array().is_some_and(|errors| {
        errors.iter().any(|error| {
            error["type"] == "RATE_LIMITED" || limited(error["message"].as_str().unwrap_or(""))
        })
    })
}

#[cfg(test)]
#[path = "github_budget_tests.rs"]
mod tests;
