//! The Claude Code subscription limits as `claude -p /usage` reports them. Only the two lines that
//! start with `Current session:` and `Current week (all models):` are read; the rest of the text
//! describes sessions and is neither stored nor logged.
use super::super::Env;
use chrono::{DateTime, Datelike, Duration as Span, NaiveDate, SecondsFormat, Utc};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

/// The command may not run longer than this.
const BUDGET: Duration = Duration::from_secs(60);
/// A written artifact younger than this is delivered again instead of asking Claude Code.
pub(super) const MIN_INTERVAL: Duration = Duration::from_secs(600);
/// The output of the command is read up to this size.
const OUTPUT_LIMIT: u64 = 1 << 20;

/// One window the report states, as the feeder readers name it.
#[derive(Debug, PartialEq)]
pub(super) struct Window {
    pub key: &'static str,
    pub used_percent: f64,
    pub resets_at: i64,
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `11am`, `11:30pm`: hour and minute on a 24-hour clock.
fn clock(text: &str) -> Option<(u32, u32)> {
    let (digits, pm) = match (text.strip_suffix("am"), text.strip_suffix("pm")) {
        (Some(digits), None) => (digits, false),
        (None, Some(digits)) => (digits, true),
        _ => return None,
    };
    let (hour, minute) = match digits.split_once(':') {
        Some((h, m)) if m.len() == 2 => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        None => (digits.parse::<u32>().ok()?, 0),
        _ => return None,
    };
    ((1..=12).contains(&hour) && minute < 60)
        .then_some((hour % 12 + if pm { 12 } else { 0 }, minute))
}

/// The reset time in UTC. Forms: `Jan 7, 2027, 11am`, `Jan 7, 11am` (the next such day) and
/// `11am` (the next such time). Any other zone than UTC is not understood.
fn reset(text: &str, now: DateTime<Utc>) -> Option<i64> {
    let text = text.strip_suffix(" (UTC)")?;
    let parts: Vec<&str> = text.split(", ").collect();
    let (date, time) = match parts.as_slice() {
        [time] => (None, *time),
        [day, time] => (Some((*day, None)), *time),
        [day, year, time] => (Some((*day, Some(*year))), *time),
        _ => return None,
    };
    let (hour, minute) = clock(time)?;
    let at = |date: NaiveDate| {
        date.and_hms_opt(hour, minute, 0)
            .map(|naive| naive.and_utc())
    };
    let found = match date {
        None => {
            let today = at(now.date_naive())?;
            if today > now {
                today
            } else {
                today + Span::days(1)
            }
        }
        Some((day, year)) => {
            let (month, number) = day.split_once(' ')?;
            let month = MONTHS.iter().position(|m| *m == month)? as u32 + 1;
            let number = number.parse::<u32>().ok()?;
            match year {
                Some(year) => at(NaiveDate::from_ymd_opt(year.parse().ok()?, month, number)?)?,
                None => {
                    let this = at(NaiveDate::from_ymd_opt(now.year(), month, number)?)?;
                    if this > now {
                        this
                    } else {
                        at(NaiveDate::from_ymd_opt(now.year() + 1, month, number)?)?
                    }
                }
            }
        }
    };
    (found > now).then(|| found.timestamp())
}

/// `8% used · resets Jan 7, 2027, 11am (UTC)` after the label; every other form is refused.
fn reading(rest: &str, now: DateTime<Utc>) -> Option<(f64, i64)> {
    let (percent, rest) = rest.trim().split_once("% used")?;
    let when = rest.strip_prefix(" \u{b7} resets ")?;
    let plain = !percent.is_empty()
        && percent.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && percent.matches('.').count() <= 1;
    let used = percent
        .parse::<f64>()
        .ok()
        .filter(|u| plain && (0.0..=100.0).contains(u))?;
    Some((used, reset(when.trim_end(), now)?))
}

/// The windows the text states. A missing, repeated or malformed line gives no window: an unknown
/// window is never reported as zero.
pub(super) fn parse(text: &str, now: DateTime<Utc>) -> Vec<Window> {
    let mut found = Vec::new();
    for (label, key) in [
        ("Current session:", "5h"),
        ("Current week (all models):", "weekly"),
    ] {
        let lines: Vec<&str> = text
            .lines()
            .filter_map(|line| line.trim().strip_prefix(label))
            .collect();
        if let [rest] = lines.as_slice() {
            if let Some((used_percent, resets_at)) = reading(rest, now) {
                found.push(Window {
                    key,
                    used_percent,
                    resets_at,
                });
            }
        }
    }
    found
}

/// The reader's rows for these windows.
pub(super) fn rows(windows: &[Window], account: Option<&str>, now: DateTime<Utc>) -> Vec<Value> {
    windows
        .iter()
        .map(|window| {
            let mut row = json!({"provider": "claude"});
            if let Some(account) = account {
                row["connection_id"] = account.into();
            }
            row["window_key"] = window.key.into();
            row["remaining_percentage"] = (100.0 - window.used_percent).into();
            row["next_reset_at"] = window.resets_at.into();
            row["created_at"] = now.to_rfc3339_opts(SecondsFormat::AutoSi, true).into();
            row
        })
        .collect()
}

/// Run `claude -p /usage --output-format json` and return its `result` text.
fn usage_text(binary: &str) -> Result<String, &'static str> {
    let mut child = Command::new(binary)
        .args(["-p", "/usage", "--output-format", "json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "no_claude_command")?;
    let stdout = child.stdout.take().ok_or("no_claude_command")?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.take(OUTPUT_LIMIT).read_to_end(&mut bytes);
        bytes
    });
    let end = Instant::now() + BUDGET;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err("claude_timeout");
            }
        }
    };
    let bytes = reader.join().map_err(|_| "claude_failed")?;
    if !status.success() {
        return Err("claude_failed");
    }
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|v| v["result"].as_str().map(str::to_owned))
        .ok_or("claude_unreadable")
}

/// Whether the artifact is younger than the minimum interval.
fn recent(out: &Path, now: SystemTime) -> bool {
    std::fs::metadata(out)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| now.duration_since(modified).ok())
        .is_some_and(|age| age < MIN_INTERVAL)
}

/// `plangraph quota native-observe --provider claude [--account ALIAS] [--out FILE]`.
pub(in crate::feeder) fn run(
    env: &Env,
    account: Option<&str>,
    out: Option<PathBuf>,
    write: bool,
) -> i32 {
    if account.is_none() {
        eprintln!("native quota: no account binding, report only");
    }
    if write {
        let (Some(out), Some(_)) = (&out, account) else {
            eprintln!("native quota: the write switch needs --account ALIAS and --out FILE");
            return 2;
        };
        if recent(out, SystemTime::now()) {
            eprintln!("native quota: the artifact is younger than 10 minutes, kept");
            return 0;
        }
    }
    let binary = env
        .get("PLANGRAPH_CLAUDE_BIN")
        .map_or("claude", String::as_str);
    let now = Utc::now();
    let windows = usage_text(binary).map(|text| parse(&text, now));
    let rows = match &windows {
        Ok(windows) if !windows.is_empty() => rows(windows, account, now),
        Ok(_) => {
            eprintln!("native quota: no observation: no_claude_observation");
            Vec::new()
        }
        Err(reason) => {
            eprintln!("native quota: no observation: {reason}");
            Vec::new()
        }
    };
    println!("{}", json!({ "rows": rows }));
    if write {
        let (Some(out), Some(_)) = (out, account) else {
            return 2;
        };
        let bytes = json!({ "rows": rows }).to_string();
        if pg_worker_core::run::record_io::atomic_write_private_in_existing_dir(
            &out,
            bytes.as_bytes(),
        )
        .is_err()
        {
            eprintln!("native quota: cannot write the artifact");
            return 1;
        }
    }
    i32::from(rows.is_empty())
}

#[cfg(test)]
mod tests;
