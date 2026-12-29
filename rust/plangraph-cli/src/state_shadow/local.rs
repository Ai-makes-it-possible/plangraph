use super::sources::{command, command_bounded, level, urgent_message, CAP};
use super::{Config, Event, Observation, Result};
use crate::decision_ledger::{row_cells, DecisionLog, DOCUMENT_LIMIT};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::Command;
use std::time::Instant;

fn open_regular(path: &Path) -> Result<File> {
    if !fs::symlink_metadata(path)
        .map_err(|_| "source file unavailable")?
        .is_file()
    {
        return Err("source is not a regular file".into());
    }
    File::open(path).map_err(|_| "source file unavailable".into())
}

pub(super) fn lines(
    config: &Config,
    source: &str,
    path: &Path,
    cursor: Value,
) -> Result<Observation> {
    let mut file = open_regular(path)?;
    let metadata = file.metadata().map_err(|_| "cannot inspect source")?;
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}", metadata.dev(), metadata.ino())
    };
    #[cfg(not(unix))]
    let identity = path.display().to_string();
    let offset = if cursor["file"] == identity
        && cursor["offset"]
            .as_u64()
            .is_some_and(|s| s <= metadata.len())
    {
        cursor["offset"].as_u64().unwrap()
    } else {
        0
    };
    file.seek(SeekFrom::Start(offset))
        .map_err(|_| "cannot seek source")?;
    let mut bytes = Vec::new();
    file.take(CAP)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read source")?;
    let complete = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    if complete == 0 && bytes.len() as u64 == CAP {
        return Err("record exceeds source limit".into());
    }
    let text = std::str::from_utf8(&bytes[..complete]).map_err(|_| "invalid source text")?;
    let mut events = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let data = if source == "transcript" {
            let row: Value = serde_json::from_str(line).map_err(|_| "invalid transcript row")?;
            if row["type"] != "queue-operation"
                || row["operation"] != "enqueue"
                || row
                    .get("sessionId")
                    .is_some_and(|id| id != &config.session_id)
            {
                continue;
            }
            row
        } else {
            json!(line)
        };
        let mut event = Event::new(source, "message", data);
        event.urgent = urgent_message(&event.data.to_string());
        event.untrusted = true;
        events.push(event);
    }
    Ok((
        json!({"file": identity, "offset":offset + complete as u64}),
        events,
        false,
    ))
}

pub(super) fn sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn git(config: &Config, args: &[&str], deadline: Instant) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(&config.data_repo).args(args);
    command(cmd, deadline)
}

/// Observe the configured decision source using the shadow's authenticated Keeper client.
pub(super) fn decision_source(
    config: &Config,
    keeper: &crate::keeper_events::Client,
    settings: &crate::site::config::Keeper,
    cursor: Value,
    deadline: Instant,
) -> Result<Observation> {
    use crate::decision_ledger::{self, Source};
    if settings.decision_source == Source::Log {
        return decisions(
            config,
            cursor,
            settings.decision_rollback.as_ref(),
            deadline,
        );
    }
    // These events are observations. Scoped visibility is sufficient to advance over hidden rows.
    ledger_decisions(config, cursor, deadline, |query| {
        decision_ledger::read_response(keeper, query, "state-shadow", true)
    })
}

/// Drain protected Git history through the import before advancing to appended rows.
fn ledger_decisions(
    config: &Config,
    cursor: Value,
    deadline: Instant,
    read: impl Fn(&str) -> Result<Value>,
) -> Result<Observation> {
    let bookmark = cursor["keeper"]
        .as_str()
        .or_else(|| cursor.as_str())
        .unwrap_or(&config.decision_base);
    let mut events = Vec::new();
    let (since, imported): (u64, String) = if let Some(seq) = bookmark.strip_prefix("keeper:") {
        (
            seq.parse()
                .map_err(|_| "invalid Keeper decision bookmark")?,
            cursor["git"]
                .as_str()
                .unwrap_or(&config.decision_base)
                .to_owned(),
        )
    } else if sha(bookmark) {
        let head = read("?head=1")?;
        let imported = head["import_commit"]
            .as_str()
            .filter(|commit| sha(commit))
            .ok_or("Keeper decision document did not report the import commit")?;
        let protected = "refs/remotes/origin/main";
        git(
            config,
            &["merge-base", "--is-ancestor", imported, protected],
            deadline,
        )?;
        // The log may already be read through a later non-decision commit on main.
        if git(
            config,
            &["merge-base", "--is-ancestor", imported, bookmark],
            deadline,
        )
        .is_err()
        {
            let (drained, unseen, _) = decisions_through(config, bookmark, imported, deadline)?;
            if drained != imported {
                return Ok((drained, unseen, false));
            }
            events = unseen;
        }
        (
            head["switch_seq"]
                .as_u64()
                .ok_or("Keeper decision document did not report the switch sequence")?,
            imported.to_owned(),
        )
    } else {
        return Err("invalid decision bookmark".into());
    };
    let reply = read(&format!("?since={since}"))?;
    let next = reply["seq"]
        .as_u64()
        .filter(|seq| *seq >= since)
        .ok_or("Keeper decision sequence moved backwards or was omitted")?;
    let mut previous = since;
    for row in reply["rows"]
        .as_array()
        .ok_or("Keeper decision changes omitted rows")?
    {
        let seq = row["seq"]
            .as_u64()
            .filter(|seq| *seq > previous && *seq <= next)
            .ok_or("invalid sequence in Keeper decision changes")?;
        let line = row["line"]
            .as_str()
            .ok_or("missing line in Keeper decision changes")?;
        if let Some(event) = decision_event(config, &format!("keeper:{seq}"), line) {
            events.push(event);
        }
        previous = seq;
    }
    Ok((
        json!({"keeper":format!("keeper:{next}"), "git":imported}),
        events,
        false,
    ))
}

/// Observe the decision lines introduced by protected Git commits.
fn decisions(
    config: &Config,
    cursor: Value,
    rollback: Option<&crate::site::config::DecisionRollback>,
    deadline: Instant,
) -> Result<Observation> {
    let bookmark = cursor["keeper"]
        .as_str()
        .or_else(|| cursor.as_str())
        .unwrap_or(&config.decision_base);
    let since = if let Some(seq) = bookmark.strip_prefix("keeper:") {
        let mapping = rollback.ok_or("Keeper decision bookmark requires a rollback mapping")?;
        if seq.parse::<u64>().ok() != Some(mapping.seq) || !sha(&mapping.commit) {
            return Err("rollback mapping must name the drained sequence and a Git commit".into());
        }
        &mapping.commit
    } else {
        bookmark
    };
    let tip = git(config, &["rev-parse", "refs/remotes/origin/main"], deadline)?;
    decisions_through(config, since, tip.trim(), deadline)
}

/// Read a pinned Git decision log with the decision document limit.
fn git_decision_log(config: &Config, commit: &str, deadline: Instant) -> Result<String> {
    let path = crate::land::finish_row::DECISIONS_LOG;
    let mut blob = Command::new("git");
    blob.current_dir(&config.data_repo)
        .args(["cat-file", "blob", &format!("{commit}:{path}")]);
    command_bounded(blob, deadline, DOCUMENT_LIMIT)
}

/// Project Git additions visible at the tip, checking their positions in parseable commits.
fn decisions_through(
    config: &Config,
    since: &str,
    tip: &str,
    deadline: Instant,
) -> Result<Observation> {
    if !sha(since) {
        return Err("invalid decision bookmark".into());
    }
    git(
        config,
        &["merge-base", "--is-ancestor", since, tip],
        deadline,
    )?;
    let range = format!("{since}..{tip}");
    let path = crate::land::finish_row::DECISIONS_LOG;
    let text = git_decision_log(config, tip, deadline)?;
    let visible: HashSet<_> = DecisionLog::parse(&text)?
        .lines()
        .filter(|line| row_cells(line).is_some())
        .collect();
    let commits = git(
        config,
        &[
            "rev-list",
            "--reverse",
            "--first-parent",
            &range,
            "--",
            path,
        ],
        deadline,
    )?;
    let mut events = Vec::new();
    for commit in commits.lines().take(100) {
        let patch = git(
            config,
            &[
                "show",
                "--format=",
                "--first-parent",
                "--diff-merges=first-parent",
                "--unified=0",
                commit,
                "--",
                path,
            ],
            deadline,
        )?;
        let mut additions = Vec::new();
        let mut line_no = None;
        for line in patch.lines() {
            if line.starts_with("@@ ") {
                line_no = line
                    .split_once(" +")
                    .and_then(|(_, range)| range.split([',', ' ']).next())
                    .and_then(|start| start.parse::<usize>().ok());
            } else if let Some(number) = line_no.as_mut() {
                if let Some(added) = line.strip_prefix('+') {
                    if visible.contains(added) {
                        additions.push((*number, added));
                    }
                    *number += 1;
                } else if line.starts_with(' ') {
                    *number += 1;
                }
            }
        }
        if additions.is_empty() {
            continue;
        }
        let text = git_decision_log(config, commit, deadline)?;
        let log = DecisionLog::parse(&text);
        for (number, added) in additions {
            // A broken historical log falls back to the validated tip.
            if log
                .as_ref()
                .is_ok_and(|log| log.lines().nth(number.saturating_sub(1)) != Some(added))
            {
                continue;
            }
            events.extend(decision_event(config, commit, added));
        }
    }
    let next = commits
        .lines()
        .nth(100)
        .map_or(tip, |_| commits.lines().nth(99).unwrap());
    Ok((json!(next), events, false))
}

/// Project a decision line into an event for the role, principal, or a watched item.
fn decision_event(config: &Config, bookmark: &str, line: &str) -> Option<Event> {
    let words: Vec<_> = line
        .split(|ch: char| ch.is_whitespace() || "|,();`".contains(ch))
        .collect();
    if !words.iter().any(|word| {
        *word == config.role
            || *word == config.principal
            || config.item_keys.iter().any(|key| word == key)
    }) {
        return None;
    }
    let kind = if words.contains(&"GO") {
        "go"
    } else if words.iter().any(|word| word.eq_ignore_ascii_case("grant")) {
        "grant"
    } else {
        "decision"
    };
    let mut event = Event::new("decisions", kind, json!({"commit":bookmark,"line":line}));
    event.urgent = kind == "go" || kind == "grant";
    Some(event)
}

pub(super) fn quota(config: &Config, cursor: Value) -> Result<Observation> {
    let mut bytes = Vec::new();
    let file = open_regular(&config.quota)?;
    // A placeholder or a stopped writer must fail the source, not report old levels as live.
    let age = file
        .metadata()
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok());
    if age.is_none_or(|age| age.as_secs() > super::quota_file::MAX_AGE_SECONDS) {
        return Err("quota status is stale".into());
    }
    file.take(CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read quota status")?;
    if bytes.len() as u64 > CAP {
        return Err("quota source exceeds limit".into());
    }
    let current = serde_json::from_slice(&bytes).map_err(|_| "invalid quota status")?;
    Ok(level("quota", "levels", current, cursor))
}

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
