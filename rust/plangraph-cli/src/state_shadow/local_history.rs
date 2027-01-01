//! Read a bounded page of history against a validated protected decision tip.
use super::super::sources::{command_bytes_bounded, CAP, OUTPUT_LIMIT};
use super::{decision_event, git, sha, watches_decision, Config, Event, Observation, Result};
use crate::decision_ledger::{physical_body, row_cells, DecisionLog, DOCUMENT_LIMIT};
use crate::land::finish_row::DECISIONS_LOG;
use pg_worker_core::review_split::{
    decision_fence_marker, decision_repair_prefix, decision_segments,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{self, Read},
    path::PathBuf,
    process::Command,
    sync::Mutex,
    time::Instant,
};

/// Limit the full historical reads even when every patch is relevant.
pub(super) const HISTORY_PAGE: usize = 4;
static VERIFIED_TIP: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);
type Counts = BTreeMap<String, usize>;

/// Project changes in visibility and checkpoint only completed commits.
pub(super) fn decisions_through(
    config: &Config,
    since: &str,
    tip: &str,
    bookmark: &Value,
    deadline: Instant,
) -> Result<Observation> {
    if !sha(since) {
        return Err("invalid decision bookmark".into());
    }
    if since == tip
        && VERIFIED_TIP.lock().ok().is_some_and(|pinned| {
            pinned
                .as_ref()
                .is_some_and(|(repo, commit)| *repo == config.data_repo && commit == tip)
        })
    {
        return Ok((unchanged_bookmark(tip, bookmark), Vec::new(), false));
    }
    git(
        config,
        &[
            "--no-replace-objects",
            "merge-base",
            "--is-ancestor",
            since,
            tip,
        ],
        deadline,
    )?;
    let bytes = match decision_log(config, tip, deadline)? {
        Snapshot::Bytes(bytes) => bytes,
        Snapshot::Oversized => projected_log(config, tip, deadline)?,
        Snapshot::Missing => return Err("protected decision tip lacks a readable blob".into()),
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| "invalid source output")?;
    let log = DecisionLog::parse(text)?;
    if let Ok(mut pinned) = VERIFIED_TIP.lock() {
        *pinned = Some((config.data_repo.clone(), tip.to_owned()));
    }
    if since == tip {
        return Ok((unchanged_bookmark(tip, bookmark), Vec::new(), false));
    }
    let tip_rows: Vec<_> = visible_rows(config, &log).collect();
    let tip_physical = count(interested(config, text.lines()));
    let previous = if bookmark["git"] == since {
        bookmark
            .get("visible")
            .map(|counts| {
                serde_json::from_value(counts.clone())
                    .map(|rows| Visibility {
                        rows,
                        damaged: true,
                    })
                    .map_err(|_| "invalid damaged decision bookmark")
            })
            .transpose()?
    } else {
        None
    };
    let mut history = History {
        config,
        tip,
        tip_counts: count(tip_rows.iter().copied()),
        tip_rows,
        tip_physical,
        previous,
        deadline,
    };
    let range = format!("{since}..{tip}");
    let commits = git(
        config,
        &[
            "--no-replace-objects",
            "rev-list",
            "--reverse",
            "--first-parent",
            &range,
            "--",
            DECISIONS_LOG,
        ],
        deadline,
    )?;
    let mut events = Vec::new();
    let mut cursor = since;
    let mut reads = 0;
    let mut commits = commits.lines().peekable();
    for commit in commits.by_ref().take(100) {
        match history.observe(cursor, commit) {
            Ok(Some(observed)) => {
                reads += 1;
                events.extend(observed);
            }
            Ok(None) => {}
            Err(error) if error == "source timeout" && cursor != since => {
                return Ok((history.bookmark(cursor), events, false));
            }
            Err(error) => return Err(error),
        }
        cursor = commit;
        if reads == HISTORY_PAGE || Instant::now() >= deadline {
            break;
        }
    }
    let next = if commits.peek().is_none() {
        history.bookmark(tip)
    } else {
        history.bookmark(cursor)
    };
    Ok((next, events, false))
}

fn unchanged_bookmark(tip: &str, bookmark: &Value) -> Value {
    if bookmark["git"] == tip && bookmark.get("visible").is_some() {
        bookmark.clone()
    } else {
        json!(tip)
    }
}

enum Snapshot {
    Missing,
    Oversized,
    Bytes(Vec<u8>),
}

/// Check the pinned entry and size before asking Git to emit the blob.
fn decision_log(config: &Config, commit: &str, deadline: Instant) -> Result<Snapshot> {
    let entry = git(
        config,
        &[
            "--no-replace-objects",
            "ls-tree",
            "-l",
            commit,
            "--",
            DECISIONS_LOG,
        ],
        deadline,
    )?;
    let Some((info, _)) = entry.split_once('\t') else {
        return Ok(Snapshot::Missing);
    };
    let mut fields = info.split_whitespace();
    if fields.nth(1) != Some("blob") {
        return Ok(Snapshot::Missing);
    }
    let size = fields
        .nth(1)
        .and_then(|size| size.parse::<u64>().ok())
        .ok_or("invalid decision blob size")?;
    if size > DOCUMENT_LIMIT {
        return Ok(Snapshot::Oversized);
    }
    let mut blob = Command::new("git");
    blob.current_dir(&config.data_repo).args([
        "--no-replace-objects",
        "cat-file",
        "blob",
        &format!("{commit}:{DECISIONS_LOG}"),
    ]);
    command_bytes_bounded(blob, deadline, DOCUMENT_LIMIT).map(Snapshot::Bytes)
}

/// Verify bytes before projecting the relevant physical lines from an oversized blob.
fn projected_log(config: &Config, commit: &str, deadline: Instant) -> Result<Vec<u8>> {
    let mut blob = Command::new("git");
    blob.current_dir(&config.data_repo).args([
        "--no-replace-objects",
        "cat-file",
        "blob",
        &format!("{commit}:{DECISIONS_LOG}"),
    ]);
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or("source timeout")?;
    pg_worker_core::host_command::output_file(&mut blob, remaining, |file| {
        verify_utf8(file, deadline)
    })
    .map_err(|error| match error.kind() {
        io::ErrorKind::TimedOut => "source timeout",
        io::ErrorKind::InvalidData => "invalid source output",
        _ => "could not validate the oversized decision document",
    })?;
    let mut git = Command::new("git");
    git.current_dir(&config.data_repo).args([
        "--no-replace-objects",
        "grep",
        "-a",
        "-h",
        "-E",
        r"^\| D-|[`]{3,}|[~]{3,}",
        commit,
        "--",
        DECISIONS_LOG,
    ]);
    let output = pg_worker_core::host_command::capture_with_environment_limit_until(
        &mut git,
        deadline,
        DOCUMENT_LIMIT as usize,
    )
    .map_err(|error| match error.kind() {
        io::ErrorKind::TimedOut => "source timeout",
        _ => "could not project the oversized decision document within the output limit",
    })?;
    match output.status.code() {
        Some(0) => Ok(output.stdout),
        Some(1) if output.stdout.is_empty() && output.stderr.is_empty() => Ok(Vec::new()),
        _ => Err("could not project the oversized decision document".into()),
    }
}

/// Validate UTF-8 in fixed chunks, carrying an incomplete code point to the next read.
fn verify_utf8(mut input: impl Read, deadline: Instant) -> io::Result<()> {
    let mut bytes = [0; 64 * 1024];
    let mut pending = 0;
    loop {
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let count = input.read(&mut bytes[pending..])?;
        if count == 0 {
            return if pending == 0 {
                Ok(())
            } else {
                Err(io::ErrorKind::InvalidData.into())
            };
        }
        let end = pending + count;
        pending = match std::str::from_utf8(&bytes[..end]) {
            Ok(_) => 0,
            Err(error) if error.error_len().is_none() => {
                bytes.copy_within(error.valid_up_to()..end, 0);
                end - error.valid_up_to()
            }
            Err(_) => return Err(io::ErrorKind::InvalidData.into()),
        };
    }
}

fn visible_rows<'a>(
    config: &'a Config,
    log: &'a DecisionLog<'a>,
) -> impl Iterator<Item = &'a str> + 'a {
    interested(
        config,
        log.physical_starts().filter_map(|(raw, first)| {
            first.and_then(|line| row_cells(line).map(|_| physical_body(raw)))
        }),
    )
}

/// Keep delivery memory while a previously observed physical row remains in the document.
fn keep_present(rows: &mut Counts, before: &Counts, physical: &Counts) -> bool {
    let mut kept = false;
    for (row, count) in before {
        let known = (*count).min(physical.get(row).copied().unwrap_or(0));
        if known > rows.get(row).copied().unwrap_or(0) {
            rows.insert(row.clone(), known);
            kept = true;
        }
    }
    kept
}

#[derive(Default)]
struct Patch {
    relevant: bool,
    deleted: bool,
    changes: BTreeMap<String, isize>,
}

#[derive(Default)]
struct Visibility {
    rows: Counts,
    damaged: bool,
}

struct History<'a> {
    config: &'a Config,
    tip: &'a str,
    tip_rows: Vec<&'a str>,
    tip_counts: Counts,
    tip_physical: Counts,
    previous: Option<Visibility>,
    deadline: Instant,
}

/// Only complete rows that can emit an observation need visibility counts.
fn interested<'a>(
    config: &'a Config,
    rows: impl Iterator<Item = &'a str> + 'a,
) -> impl Iterator<Item = &'a str> + 'a {
    rows.filter(|line| row_cells(line).is_some() && watches_decision(config, line))
}

/// Count repeated rows without confusing their physical occurrences.
fn count<'a>(rows: impl Iterator<Item = &'a str>) -> Counts {
    let mut counts = Counts::new();
    for row in rows {
        *counts.entry(row.to_owned()).or_default() += 1;
    }
    counts
}

impl History<'_> {
    /// Read a bounded patch and recognize changed physical rows and logical fence markers.
    fn patch(&self, commit: &str) -> Result<Patch> {
        let mut command = Command::new("git");
        command.current_dir(&self.config.data_repo).args([
            "--no-replace-objects",
            "show",
            "--format=",
            "--first-parent",
            "--diff-merges=first-parent",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--text",
            "--unified=0",
            commit,
            "--",
            DECISIONS_LOG,
        ]);
        let bytes = match command_bytes_bounded(command, self.deadline, CAP) {
            Ok(bytes) => bytes,
            Err(error) if error == OUTPUT_LIMIT => {
                // Readable snapshots can still establish visibility without a full patch.
                return Ok(Patch {
                    relevant: true,
                    ..Patch::default()
                });
            }
            Err(error) => return Err(error),
        };
        let mut patch = Patch::default();
        let mut in_hunk = false;
        for line in bytes.split_inclusive(|&byte| byte == b'\n') {
            if line.starts_with(b"@@ ") {
                in_hunk = true;
            } else if !in_hunk {
                patch.deleted |= line.strip_suffix(b"\n") == Some(b"+++ /dev/null");
            } else if let Some((&sign @ (b'+' | b'-'), body)) = line.split_first() {
                let Ok(changed) = std::str::from_utf8(body) else {
                    // Adding or removing an undecodable line can change source validity.
                    patch.relevant = true;
                    continue;
                };
                let line = physical_body(changed);
                patch.relevant |=
                    decision_segments(line).any(|(line, _)| decision_fence_marker(line).is_some());
                if row_cells(line).is_some() && watches_decision(self.config, line) {
                    patch.relevant = true;
                    *patch.changes.entry(line.to_owned()).or_default() +=
                        if sign == b'+' { 1 } else { -1 };
                }
            }
        }
        Ok(patch)
    }

    /// Save only extra visibility state that cannot be recovered from a readable bookmark.
    fn bookmark(&self, cursor: &str) -> Value {
        match &self.previous {
            Some(previous) if previous.damaged => json!({"git": cursor, "visible":previous.rows}),
            _ => json!(cursor),
        }
    }

    /// Use each readable commit's own projection. Damaged history needs a tip-confirmed patch.
    fn observe(&mut self, cursor: &str, commit: &str) -> Result<Option<Vec<Event>>> {
        let patch = self.patch(commit)?;
        if !patch.relevant {
            return Ok(None);
        }
        if self.previous.is_none() {
            self.previous = Some(self.previous_visibility(cursor)?);
        }
        let before = &self
            .previous
            .as_ref()
            .expect("history position loaded")
            .rows;
        let mut after = Visibility::default();
        let mut events = Vec::new();
        if commit == self.tip {
            self.visit_visible(
                before,
                self.tip_rows.iter().copied(),
                &mut after.rows,
                &mut events,
                commit,
            );
            after.damaged = keep_present(&mut after.rows, before, &self.tip_physical);
        } else if !patch.deleted {
            let snapshot = decision_log(self.config, commit, self.deadline)?;
            let projected = if matches!(&snapshot, Snapshot::Oversized) {
                projected_log(self.config, commit, self.deadline).ok()
            } else {
                None
            };
            let bytes = match &snapshot {
                Snapshot::Bytes(bytes) => Some(bytes.as_slice()),
                Snapshot::Oversized => projected.as_deref(),
                Snapshot::Missing => None,
            };
            if let Some(log) = bytes.and_then(readable) {
                let physical = count(interested(self.config, log.raw().lines()));
                self.visit_visible(
                    before,
                    visible_rows(self.config, &log),
                    &mut after.rows,
                    &mut events,
                    commit,
                );
                after.damaged = keep_present(&mut after.rows, before, &physical);
            } else if !matches!(snapshot, Snapshot::Missing) {
                after.damaged = true;
                after.rows = self.damaged_counts(bytes, before, &patch);
                let mut reported = Counts::new();
                for &row in &self.tip_rows {
                    let seen = reported.entry(row.to_owned()).or_default();
                    *seen += 1;
                    let increase = after
                        .rows
                        .get(row)
                        .copied()
                        .unwrap_or(0)
                        .saturating_sub(before.get(row).copied().unwrap_or(0));
                    if *seen <= increase {
                        events.extend(decision_event(self.config, commit, row));
                    }
                }
            }
        }
        self.previous = Some(after);
        Ok(Some(events))
    }

    /// Maintain visible multiplicity in actual document order.
    fn visit_visible<'a>(
        &self,
        before: &Counts,
        rows: impl Iterator<Item = &'a str>,
        after: &mut Counts,
        events: &mut Vec<Event>,
        commit: &str,
    ) {
        for row in rows {
            let count = after.entry(row.to_owned()).or_default();
            *count += 1;
            if *count > before.get(row).copied().unwrap_or(0) {
                events.extend(decision_event(self.config, commit, row));
            }
        }
    }

    /// Establish visibility at a legacy cursor that has no stored damaged-span state.
    fn previous_visibility(&self, cursor: &str) -> Result<Visibility> {
        let snapshot = decision_log(self.config, cursor, self.deadline)?;
        let projected;
        let bytes = match &snapshot {
            Snapshot::Missing => return Ok(Visibility::default()),
            Snapshot::Bytes(bytes) => Some(bytes.as_slice()),
            Snapshot::Oversized => {
                projected = projected_log(self.config, cursor, self.deadline).ok();
                projected.as_deref()
            }
        };
        if let Some(log) = bytes.and_then(readable) {
            return Ok(Visibility {
                rows: count(visible_rows(self.config, &log)),
                damaged: false,
            });
        }
        let mut rows = self.damaged_counts(bytes, &Counts::new(), &self.patch(cursor)?);
        if let Some(bytes) = bytes.filter(|bytes| std::str::from_utf8(bytes).is_err()) {
            // The older bookmark recorded only a commit. Its patch reader could already emit
            // every intact physical row, whether or not another line decoded.
            let existing = count(interested(
                self.config,
                bytes
                    .split(|&byte| byte == b'\n')
                    .filter_map(|line| std::str::from_utf8(line).ok())
                    .map(|line| line.strip_suffix('\r').unwrap_or(line)),
            ));
            keep_present(&mut rows, &self.tip_counts, &existing);
        }
        if let Some(prefix) = bytes
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(decision_repair_prefix)
        {
            let log = DecisionLog::parse(prefix)?;
            for (row, visible) in count(visible_rows(self.config, &log)) {
                let current = rows.entry(row).or_default();
                *current = (*current).max(visible);
            }
        }
        Ok(Visibility {
            rows,
            damaged: true,
        })
    }

    /// Add only complete physical changes confirmed by the tip, carrying prior visibility forward.
    fn damaged_counts(&self, bytes: Option<&[u8]>, before: &Counts, patch: &Patch) -> Counts {
        let mut after = before.clone();
        let closed_prefix = bytes
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(decision_repair_prefix)
            .and_then(|prefix| DecisionLog::parse(prefix).ok());
        for (row, change) in &patch.changes {
            if let Some(&limit) = self.tip_counts.get(row).filter(|_| *change > 0) {
                if closed_prefix.as_ref().is_some_and(|log| {
                    let raw = log.raw().lines().filter(|line| *line == row).count();
                    let shown = visible_rows(self.config, log)
                        .filter(|line| *line == row)
                        .count();
                    raw > shown
                        && bytes.is_some_and(|bytes| {
                            bytes
                                .split_inclusive(|&byte| byte == b'\n')
                                .filter_map(|line| std::str::from_utf8(line).ok())
                                .filter(|line| physical_body(line) == row)
                                .count()
                                == raw
                        })
                }) {
                    continue;
                }
                let current = after.entry(row.to_owned()).or_default();
                *current = (*current).max(current.saturating_add_signed(*change).min(limit));
            }
        }
        if let Some(bytes) = bytes {
            let physical = count(interested(
                self.config,
                bytes
                    .split_inclusive(|&byte| byte == b'\n')
                    .filter_map(|line| std::str::from_utf8(line).ok())
                    .map(physical_body),
            ));
            after.retain(|row, known| {
                *known = (*known).min(physical.get(row).copied().unwrap_or(0));
                *known > 0
            });
        }
        after
    }
}

/// Only well-formed UTF-8 snapshots with a balanced fence can supply all visible rows.
fn readable(bytes: &[u8]) -> Option<DecisionLog<'_>> {
    DecisionLog::parse(std::str::from_utf8(bytes).ok()?).ok()
}
