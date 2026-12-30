//! Read a bounded page of history against a validated protected decision tip.
use super::super::sources::command_bounded;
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
    let text = decision_log(config, tip, deadline)?;
    let log = DecisionLog::parse(&text)?;
    if let Ok(mut pinned) = VERIFIED_TIP.lock() {
        *pinned = Some((config.data_repo.clone(), tip.to_owned()));
    }
    if since == tip {
        return Ok((json!(tip), Vec::new(), false));
    }
    let mut visible = HashMap::new();
    for line in log.lines().filter(|line| row_cells(line).is_some()) {
        *visible.entry(line).or_insert(0) += 1;
    }
    let mut history = History {
        config,
        tip,
        tip_text: &text,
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
fn decision_log(config: &Config, commit: &str, deadline: Instant) -> Result<String> {
    let mut blob = Command::new("git");
    blob.current_dir(&config.data_repo).args([
        "cat-file",
        "blob",
        &format!("{commit}:{DECISIONS_LOG}"),
    ]);
    command_bounded(blob, deadline, DOCUMENT_LIMIT)
}

struct History<'a> {
    config: &'a Config,
    tip: &'a str,
    tip_text: &'a str,
    visible: HashMap<&'a str, usize>,
    previous: Option<HashMap<&'a str, usize>>,
    deadline: Instant,
}

impl<'a> History<'a> {
    /// Compare an affected snapshot with its predecessor, retaining tip-visible rows only.
    fn observe(&mut self, cursor: &str, commit: &str) -> Result<Option<Vec<Event>>> {
        let patch = git(
            self.config,
            &[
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
            ],
            self.deadline,
        )?;
        let relevant = patch
            .lines()
            .skip_while(|line| !line.starts_with("@@ "))
            .filter_map(|line| line.strip_prefix(['+', '-']))
            .any(|changed| {
                decision_segments(changed).any(|(line, _)| {
                    self.visible.contains_key(line) || decision_fence_marker(line).is_some()
                })
            });
        if !relevant {
            return Ok(None);
        }
        let before = if let Some(previous) = self.previous.take() {
            previous
        } else {
            self.previous_visibility(cursor)?
        };
        let mut events = Vec::new();
        let mut after = HashMap::new();
        let mut visit = |line| {
            let count = after.entry(line).or_insert(0);
            *count += 1;
            if *count > before.get(line).copied().unwrap_or(0) {
                events.extend(decision_event(self.config, commit, line));
            }
        };
        if commit == self.tip {
            self.visit(self.tip_text, &mut visit);
        } else if !patch
            .lines()
            .take_while(|line| !line.starts_with("@@ "))
            .any(|line| line == "+++ /dev/null")
        {
            let current = decision_log(self.config, commit, self.deadline)?;
            self.visit(&current, &mut visit);
        }
        self.previous = Some(after);
        Ok(Some(events))
    }

    /// A missing historical file has no rows. Other Git failures remain read failures.
    fn previous_visibility(&self, cursor: &str) -> Result<HashMap<&'a str, usize>> {
        let mut counts = HashMap::new();
        if !git(
            self.config,
            &["ls-tree", cursor, "--", DECISIONS_LOG],
            self.deadline,
        )?
        .is_empty()
        {
            let text = decision_log(self.config, cursor, self.deadline)?;
            self.visit(&text, |line| *counts.entry(line).or_insert(0) += 1);
        }
        Ok(counts)
    }

    /// A broken historical blob can contribute only rows present in the valid protected tip.
    fn visit(&self, text: &str, mut visit: impl FnMut(&'a str)) {
        match DecisionLog::parse(text) {
            Ok(log) => log
                .lines()
                .filter_map(|line| self.visible.get_key_value(line).map(|(&line, _)| line))
                .for_each(visit),
            Err(_) => {
                let mut seen = HashMap::new();
                for (line, _) in decision_segments(text) {
                    if let Some((&line, &limit)) = self.visible.get_key_value(line) {
                        let count = seen.entry(line).or_insert(0);
                        if *count < limit {
                            *count += 1;
                            visit(line);
                        }
                    }
                }
            }
        }
    }
}
