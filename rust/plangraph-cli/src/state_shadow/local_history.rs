//! Read a bounded page of history against a validated protected decision tip.
use super::super::sources::{command_bytes_bounded, CAP};
use super::{decision_event, git, sha, Config, Event, Observation, Result};
use crate::decision_ledger::{row_cells, DecisionLog, DOCUMENT_LIMIT};
use crate::land::finish_row::DECISIONS_LOG;
use pg_worker_core::review_split::{decision_fence_marker, decision_segments};
use serde_json::json;
use std::{collections::HashMap, path::PathBuf, process::Command, sync::Mutex, time::Instant};

/// Limit the full historical reads even when every patch is relevant.
pub(super) const HISTORY_PAGE: usize = 4;
static VERIFIED_TIP: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

/// Project changes in visibility and checkpoint only completed commits.
pub(super) fn decisions_through(
    config: &Config,
    since: &str,
    tip: &str,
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
        return Ok((json!(tip), Vec::new(), false));
    }
    git(
        config,
        &["merge-base", "--is-ancestor", since, tip],
        deadline,
    )?;
    let bytes = decision_log(config, tip, deadline)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "invalid source output")?;
    let log = DecisionLog::parse(text)?;
    if let Ok(mut pinned) = VERIFIED_TIP.lock() {
        *pinned = Some((config.data_repo.clone(), tip.to_owned()));
    }
    if since == tip {
        return Ok((json!(tip), Vec::new(), false));
    }
    let mut visible = HashMap::new();
    let mut order = Vec::new();
    for line in log.lines().filter(|line| row_cells(line).is_some()) {
        *visible.entry(line).or_insert(0) += 1;
        order.push(line);
    }
    let mut history = History {
        config,
        tip,
        order,
        visible,
        previous: None,
        deadline,
    };
    let range = format!("{since}..{tip}");
    let commits = git(
        config,
        &[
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
                return Ok((json!(cursor), events, false));
            }
            Err(error) => return Err(error),
        }
        cursor = commit;
        if reads == HISTORY_PAGE || Instant::now() >= deadline {
            break;
        }
    }
    let next = if commits.peek().is_none() {
        tip
    } else {
        cursor
    };
    Ok((json!(next), events, false))
}

/// Read a pinned Git decision log with the decision document limit.
fn decision_log(config: &Config, commit: &str, deadline: Instant) -> Result<Vec<u8>> {
    let mut blob = Command::new("git");
    blob.current_dir(&config.data_repo).args([
        "--no-replace-objects",
        "cat-file",
        "blob",
        &format!("{commit}:{DECISIONS_LOG}"),
    ]);
    command_bytes_bounded(blob, deadline, DOCUMENT_LIMIT)
}

#[derive(Default)]
struct Patch<'a> {
    relevant: bool,
    deleted: bool,
    changes: HashMap<&'a str, isize>,
}

struct History<'a> {
    config: &'a Config,
    tip: &'a str,
    order: Vec<&'a str>,
    visible: HashMap<&'a str, usize>,
    previous: Option<HashMap<&'a str, usize>>,
    deadline: Instant,
}

impl<'a> History<'a> {
    fn patch(&self, commit: &str) -> Result<Patch<'a>> {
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
        let bytes = command_bytes_bounded(command, self.deadline, CAP)?;
        let mut patch = Patch::default();
        let mut in_hunk = false;
        for line in bytes.split(|&byte| byte == b'\n') {
            if line.starts_with(b"@@ ") {
                in_hunk = true;
            } else if !in_hunk {
                patch.deleted |= line == b"+++ /dev/null";
            } else if let Some((&sign @ (b'+' | b'-'), body)) = line.split_first() {
                let Ok(changed) = std::str::from_utf8(body) else {
                    // Adding or removing an undecodable line can change source validity.
                    patch.relevant = true;
                    continue;
                };
                for (line, _) in decision_segments(changed) {
                    patch.relevant |= decision_fence_marker(line).is_some();
                    if let Some((&line, _)) = self.visible.get_key_value(line) {
                        patch.relevant = true;
                        *patch.changes.entry(line).or_default() +=
                            if sign == b'+' { 1 } else { -1 };
                    }
                }
            }
        }
        Ok(patch)
    }

    /// Compare an affected snapshot with its predecessor, retaining tip-visible rows only.
    fn observe(&mut self, cursor: &str, commit: &str) -> Result<Option<Vec<Event>>> {
        let patch = self.patch(commit)?;
        if !patch.relevant {
            return Ok(None);
        }
        let before = if let Some(previous) = self.previous.take() {
            previous
        } else {
            self.previous_visibility(cursor)?
        };
        let after = if commit == self.tip {
            self.visible.clone()
        } else if patch.deleted {
            HashMap::new()
        } else {
            let current = decision_log(self.config, commit, self.deadline)?;
            self.visible_counts(&current)
                .unwrap_or_else(|| self.damaged_counts(&current, &before, &patch))
        };
        let mut events = Vec::new();
        // Use protected tip order, including the order of distinct rows in one commit.
        let mut seen = HashMap::new();
        for &line in &self.order {
            if let Some(&count) = after.get(line) {
                let ordinal = seen.entry(line).or_insert(0);
                *ordinal += 1;
                if *ordinal <= count.saturating_sub(before.get(line).copied().unwrap_or(0)) {
                    events.extend(decision_event(self.config, commit, line));
                }
            }
        }
        self.previous = Some(after);
        Ok(Some(events))
    }

    /// A missing historical file has no rows. Other Git failures remain read failures.
    fn previous_visibility(&self, cursor: &str) -> Result<HashMap<&'a str, usize>> {
        if git(
            self.config,
            &["ls-tree", cursor, "--", DECISIONS_LOG],
            self.deadline,
        )?
        .is_empty()
        {
            return Ok(HashMap::new());
        }
        let bytes = decision_log(self.config, cursor, self.deadline)?;
        if let Some(counts) = self.visible_counts(&bytes) {
            return Ok(counts);
        }
        let prefix = std::str::from_utf8(&bytes).map_or_else(
            |_| HashMap::new(),
            |text| self.count(pg_worker_core::review_split::decision_repair_lines(text).flatten()),
        );
        let mut counts = self.damaged_counts(&bytes, &HashMap::new(), &self.patch(cursor)?);
        for (line, count) in prefix {
            let existing = counts.entry(line).or_default();
            *existing = count.max(*existing);
        }
        Ok(counts)
    }

    fn visible_counts(&self, bytes: &[u8]) -> Option<HashMap<&'a str, usize>> {
        let log = DecisionLog::parse(std::str::from_utf8(bytes).ok()?).ok()?;
        Some(self.count(log.lines()))
    }

    fn count<'b>(&self, lines: impl Iterator<Item = &'b str>) -> HashMap<&'a str, usize> {
        let mut counts = HashMap::new();
        for line in lines {
            if let Some((&line, &limit)) = self.visible.get_key_value(line) {
                let count = counts.entry(line).or_insert(0);
                *count = limit.min(*count + 1);
            }
        }
        counts
    }

    /// Only a physical addition can introduce a row when historical visibility is unknown.
    fn damaged_counts(
        &self,
        bytes: &[u8],
        before: &HashMap<&'a str, usize>,
        patch: &Patch<'a>,
    ) -> HashMap<&'a str, usize> {
        self.count(
            bytes
                .split(|&byte| byte == b'\n')
                .filter_map(|line| std::str::from_utf8(line).ok())
                .flat_map(|line| decision_segments(line).map(|(line, _)| line)),
        )
        .into_iter()
        .filter_map(|(line, limit)| {
            let prior = before.get(line).copied().unwrap_or(0);
            let change = patch.changes.get(line).copied().unwrap_or(0).max(0);
            let count = prior.saturating_add_signed(change).min(limit);
            (count > 0).then_some((line, count))
        })
        .collect()
    }
}
