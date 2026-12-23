//! The newest Codex rate limit that the native session files of this account hold. Only the event
//! time, the used percent, the window and the reset time leave those files.
use super::super::Env;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// One publication pass may not spend longer than this on reading sessions.
const SCAN_BUDGET: Duration = Duration::from_secs(60);
/// A file last written this long before the newest event cannot hold a newer one.
const WRITE_SLACK: i64 = 3_600;
/// The per-host switch that lets `native-observe` and `native-merge` write their output.
pub(in crate::feeder) const WRITE_SWITCH: &str = "PLANGRAPH_NATIVE_QUOTA_WRITE";

#[derive(Deserialize)]
struct Record {
    timestamp: Option<Value>,
    payload: Option<Payload>,
}
#[derive(Deserialize)]
struct Payload {
    rate_limits: Option<RateLimits>,
}
#[derive(Deserialize)]
struct RateLimits {
    limit_id: Option<Value>,
    primary: Option<Primary>,
}
#[derive(Deserialize)]
struct Primary {
    used_percent: Option<Value>,
    window_minutes: Option<Value>,
    resets_at: Option<Value>,
}

/// The allowed numbers of one event; `None` marks a value that was absent or of another type.
#[derive(Clone, Copy, PartialEq)]
struct Reading {
    used: Option<f64>,
    minutes: Option<u64>,
    resets: Option<i64>,
}

#[derive(Debug, PartialEq)]
pub(in crate::feeder) struct Observation {
    pub at: DateTime<Utc>,
    pub used_percent: f64,
    pub window_minutes: u64,
    pub resets_at: i64,
}

/// The window key the feeder readers know for a duration in minutes.
pub(super) fn window_key(minutes: u64) -> String {
    match minutes {
        1_440 => "daily".into(),
        10_080 => "weekly".into(),
        m if m % 1_440 == 0 => format!("{}d", m / 1_440),
        m if m % 60 == 0 => format!("{}h", m / 60),
        m => format!("{m}m"),
    }
}

impl Observation {
    /// The reader's row for this observation; without an account binding it names no connection.
    pub(in crate::feeder) fn row(&self, account: Option<&str>) -> Value {
        let mut row = json!({"provider": "codex"});
        if let Some(account) = account {
            row["connection_id"] = account.into();
        }
        row["window_key"] = window_key(self.window_minutes).into();
        row["remaining_percentage"] = (100.0 - self.used_percent).into();
        row["next_reset_at"] = self.resets_at.into();
        row["created_at"] = self.at.to_rfc3339_opts(SecondsFormat::AutoSi, true).into();
        row
    }
}

/// What the files read so far say about the newest event.
#[derive(Default)]
struct Newest {
    event: Option<(DateTime<Utc>, Reading)>,
    ambiguous: bool,
    undated: bool,
    malformed: bool,
}

impl Newest {
    /// Take one complete line; lines without a rate limit are not looked into.
    fn line(&mut self, line: &[u8]) {
        let Ok(text) = std::str::from_utf8(line) else {
            return;
        };
        if !text.contains("\"rate_limits\"") {
            return;
        }
        let Ok(record) = serde_json::from_str::<Record>(text) else {
            self.malformed = true;
            return;
        };
        let Some(limits) = record.payload.and_then(|p| p.rate_limits) else {
            return;
        };
        if limits.limit_id.as_ref().and_then(Value::as_str) != Some("codex") {
            return;
        }
        let Some(at) = record
            .timestamp
            .as_ref()
            .and_then(Value::as_str)
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.to_utc())
        else {
            self.undated = true;
            return;
        };
        let primary = limits.primary.as_ref();
        let reading = Reading {
            used: primary
                .and_then(|p| p.used_percent.as_ref())
                .and_then(Value::as_f64),
            minutes: primary
                .and_then(|p| p.window_minutes.as_ref())
                .and_then(Value::as_u64),
            resets: primary
                .and_then(|p| p.resets_at.as_ref())
                .and_then(Value::as_i64),
        };
        match self.event {
            Some((newest, _)) if at < newest => {}
            Some((newest, seen)) if at == newest => self.ambiguous |= seen != reading,
            _ => {
                self.event = Some((at, reading));
                self.ambiguous = false;
            }
        }
    }

    /// The observation, or the fixed reason why this account has none.
    fn finish(self, now: DateTime<Utc>) -> Result<Observation, &'static str> {
        if self.undated {
            return Err("invalid_timestamp");
        }
        let Some((at, reading)) = self.event else {
            return Err(if self.malformed {
                "malformed_record"
            } else {
                "no_codex_observation"
            });
        };
        if self.ambiguous {
            return Err("ambiguous_observation");
        }
        if at > now {
            return Err("future_observation");
        }
        let used = reading.used.filter(|u| (0.0..=100.0).contains(u));
        let minutes = reading.minutes.filter(|m| *m > 0);
        let resets = reading
            .resets
            .filter(|r| *r > at.timestamp() && DateTime::<Utc>::from_timestamp(*r, 0).is_some());
        match (used, minutes, resets) {
            (Some(used_percent), Some(window_minutes), Some(resets_at)) => Ok(Observation {
                at,
                used_percent,
                window_minutes,
                resets_at,
            }),
            _ => Err("invalid_reading"),
        }
    }
}

/// Collect the `.jsonl` files at the root and in the year/month/day layout; links are skipped.
fn session_files(
    dir: &Path,
    depth: u8,
    files: &mut Vec<(SystemTime, PathBuf)>,
) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() && depth < 3 {
            session_files(&path, depth + 1, files)?;
        } else if kind.is_file() && path.extension().is_some_and(|e| e == "jsonl") {
            files.push((entry.metadata()?.modified()?, path));
        }
    }
    Ok(())
}

/// Read one file's complete lines into `newest`; an unterminated last line is still being written.
fn read_session(path: &Path, newest: &mut Newest, end: Instant) -> Result<(), &'static str> {
    let file = std::fs::File::open(path).map_err(|_| "scan_incomplete")?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    loop {
        if Instant::now() >= end {
            return Err("scan_incomplete");
        }
        line.clear();
        let read = reader
            .read_until(b'\n', &mut line)
            .map_err(|_| "scan_incomplete")?;
        if read == 0 || line.last() != Some(&b'\n') {
            return Ok(());
        }
        newest.line(&line);
    }
}

/// The newest Codex observation by event time across the session files below `sessions`.
pub(in crate::feeder) fn scan(
    sessions: &Path,
    now: DateTime<Utc>,
) -> Result<Observation, &'static str> {
    let end = Instant::now() + SCAN_BUDGET;
    let mut files = Vec::new();
    // The directory itself may be a link to another disk; links inside it are skipped.
    match std::fs::metadata(sessions) {
        Ok(meta) if meta.is_dir() => {}
        _ => return Err("no_session_source"),
    }
    session_files(sessions, 0, &mut files).map_err(|_| "scan_incomplete")?;
    files.sort_by_key(|file| std::cmp::Reverse(file.0));
    let mut newest = Newest::default();
    for (modified, path) in files {
        let modified = DateTime::<Utc>::from(modified).timestamp();
        if newest
            .event
            .is_some_and(|(at, _)| modified.saturating_add(WRITE_SLACK) < at.timestamp())
        {
            break;
        }
        read_session(&path, &mut newest, end)?;
    }
    newest.finish(now)
}

/// An opaque account binding the deployment owner supplies.
pub(super) fn valid_account(account: &str) -> bool {
    !account.is_empty()
        && account.len() <= 64
        && account
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// `plangraph quota native-observe [--account ALIAS] [--out FILE]`.
pub(super) fn run(env: &Env, args: &[String]) -> i32 {
    let (mut account, mut out) = (None, None);
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        match (flag.as_str(), rest.next()) {
            ("--account", Some(value)) if valid_account(value) => account = Some(value.as_str()),
            ("--out", Some(value)) if !value.is_empty() => out = Some(PathBuf::from(value)),
            _ => {
                eprintln!("usage: plangraph quota native-observe [--account ALIAS] [--out FILE]");
                return 2;
            }
        }
    }
    let write = env.get(WRITE_SWITCH).is_some_and(|v| v == "1");
    let home = env.get("HOME").or_else(|| env.get("USERPROFILE"));
    let found = home
        .ok_or("no_session_source")
        .and_then(|home| scan(&Path::new(home).join(".codex/sessions"), Utc::now()));
    let rows: Vec<Value> = match &found {
        Ok(observation) => vec![observation.row(account)],
        Err(reason) => {
            eprintln!("native quota: no observation: {reason}");
            Vec::new()
        }
    };
    if account.is_none() {
        eprintln!("native quota: no account binding, report only");
    }
    println!("{}", json!({ "rows": rows }));
    if write {
        let Some(out) = out else {
            eprintln!("native quota: the write switch needs --out FILE");
            return 2;
        };
        // Always this tick's result, so delivery can never reuse an earlier one.
        let bound = if account.is_some() {
            rows.as_slice()
        } else {
            &[]
        };
        let bytes = json!({ "rows": bound }).to_string();
        if pg_worker_core::run::record_io::atomic_write_private_in_existing_dir(
            &out,
            bytes.as_bytes(),
        )
        .is_err()
        {
            eprintln!("native quota: cannot write the artifact");
            return 1;
        }
        return i32::from(bound.is_empty());
    }
    if out.is_some() {
        eprintln!("native quota: report only, {WRITE_SWITCH} is not 1");
    }
    i32::from(rows.is_empty())
}
