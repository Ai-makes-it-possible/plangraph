//! Decode the allowlisted telemetry events and assemble bounded host observations.
use super::{checkout, checkpoint::Offer, Cursor, Harness, LocalPath};
use pg_worker_core::resource_history::harness::{
    branch_tag, codex_turn_marker, model_name, sanitize, session_tag, Coverage, Page, Session,
    Tokens, MAX_RECORDS,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Deserialize, Serialize)]
pub(super) struct Usage {
    pub(super) tokens: Tokens,
    pub(super) model: Option<String>,
    pub(super) at: i64,
}

#[derive(Default)]
pub(super) struct Snapshot {
    pub(super) rows: Vec<Session>,
    pub(super) incomplete: bool,
    pub(super) skipped: u64,
    pub(super) errors: u64,
    pub(super) reason: Option<&'static str>,
}

impl Snapshot {
    /// Offer fresh revisions first, reserving room for open sessions and replaying older rows.
    pub(super) fn page(
        self,
        roles: Option<&checkout::Roles>,
        now: i64,
        offers: &mut BTreeMap<String, Offer>,
    ) -> Page {
        let mut sessions = BTreeMap::<String, Session>::new();
        for mut row in self.rows {
            if let Some(roles) = roles {
                roles.apply(&mut row);
            } else {
                row.branch = None;
            }
            if row.role.is_none() && row.repository.is_none() {
                continue;
            }
            row.role.get_or_insert_with(|| "unknown".into());
            let Some(mut row) = sanitize(row) else {
                continue;
            };
            row.ended = row.closed_at(now);
            let current = sessions
                .entry(row.id.clone())
                .or_insert_with(|| row.clone());
            let evidence = |row: &Session| (row.evidence(), row.repository.is_some(), row.role_at);
            if evidence(&row) > evidence(current) {
                *current = row;
            }
        }
        offers.retain(|id, _| sessions.contains_key(id));
        let sequence = offers
            .values()
            .map(|offer| offer.sequence)
            .max()
            .unwrap_or_default()
            .saturating_add(1);
        let mut records: Vec<_> = sessions
            .into_values()
            .map(|row| {
                let revision =
                    session_tag(&serde_json::to_string(&row).expect("scalar session summary"));
                let prior = offers.get(&row.id);
                let pending = prior.is_none_or(|offer| offer.revision != revision);
                (row, revision, pending, prior.map(|offer| offer.sequence))
            })
            .collect();
        records.sort_unstable_by(|a, b| {
            (!a.2, a.3, a.0.last, &a.0.id).cmp(&(!b.2, b.3, b.0.last, &b.0.id))
        });

        let mut remaining = records.iter().filter(|row| row.2).count();
        let mut page = Vec::with_capacity(MAX_RECORDS);
        let mut rest = Vec::new();
        for record in records {
            if page.len() < MAX_RECORDS / 4 && record.0.closed_at(now).is_none() {
                page.push(record);
            } else {
                rest.push(record);
            }
        }
        page.extend(rest.into_iter().take(MAX_RECORDS - page.len()));
        let records = page
            .into_iter()
            .map(|(row, revision, pending, _)| {
                remaining -= usize::from(pending);
                offers.insert(row.id.clone(), Offer { revision, sequence });
                row
            })
            .collect();
        Page {
            records,
            coverage: Coverage {
                complete: !self.incomplete
                    && self.skipped == 0
                    && self.errors == 0
                    && remaining == 0
                    && self.reason.is_none(),
                skipped_lines: self.skipped,
                scan_errors: self.errors,
                backlog: remaining,
                reason: self
                    .reason
                    .or(self.incomplete.then_some("scan_incomplete"))
                    .map(str::to_owned),
            },
        }
    }
}

/// The UTC timestamp of a harness event.
fn stamp(row: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(row.as_str()?)
        .ok()
        .map(|at| at.timestamp())
}

/// Once usage spans distinct models, the cumulative total stays explicitly mixed.
pub(super) fn merge_model(model: &mut Option<String>, current: Option<&str>) {
    let Some(current) = current else {
        return;
    };
    match model.as_deref() {
        None => *model = Some(current.into()),
        Some(prior) if prior != current && prior != "mixed" => *model = Some("mixed".into()),
        _ => {}
    }
}

/// Keep unattributed usage distinct when another turn names a known model.
fn observed_model(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(|name| model_name(name).unwrap_or_else(|| "unknown".into()))
}

/// The activity and message ledger of each parent, including its discovered child files.
pub(super) fn summaries(cursors: &BTreeMap<LocalPath, Cursor>) -> Vec<Session> {
    let mut children = BTreeMap::<PathBuf, Vec<&Cursor>>::new();
    for (path, cursor) in cursors {
        if let Some(parent) = subagent_parent(path.path()) {
            children.entry(parent).or_default().push(cursor);
        }
    }
    cursors
        .iter()
        .filter_map(|(path, cursor)| {
            if cursor.summary.id.is_empty() || subagent_parent(path.path()).is_some() {
                return None;
            }
            if cursor.summary.claude {
                Some(claude_summary(
                    cursor,
                    children.get(path.path()).map_or(&[], Vec::as_slice),
                ))
            } else {
                let mut row = cursor.summary.clone();
                row.turn_ended = cursor.turn_end;
                Some(row)
            }
        })
        .collect()
}

/// Bind child transcripts by the harness's session directory, independently of child IDs.
fn subagent_parent(path: &Path) -> Option<PathBuf> {
    let agents = path.parent()?;
    if agents.file_name()? != "subagents" {
        return None;
    }
    let mut session = agents.parent()?.as_os_str().to_owned();
    session.push(".jsonl");
    Some(session.into())
}

/// Count inherited message IDs once, preferring the original parent entry over a child copy.
pub(super) fn claude_summary(parent: &Cursor, children: &[&Cursor]) -> Session {
    let mut row = parent.summary.clone();
    let mut child_usage = BTreeMap::<&str, &Usage>::new();
    for child in children {
        row.last = row.last.max(child.summary.last);
        row.scan_pending |= child.summary.scan_pending;
        for (id, usage) in &child.claude_usage {
            if parent.claude_usage.contains_key(id) {
                continue;
            }
            let prior = child_usage.entry(id).or_insert(usage);
            let weight = |usage: &Usage| (usage.tokens.total, usage.at);
            if weight(usage) > weight(prior) {
                *prior = usage;
            }
        }
    }
    for usage in parent
        .claude_usage
        .values()
        .chain(child_usage.into_values())
    {
        row.tokens = Some(row.tokens.unwrap_or_default().plus(usage.tokens));
        merge_model(&mut row.model, usage.model.as_deref());
    }
    row
}

/// A session id is only accepted from the harness's UUID field.
fn id(value: &Value) -> Option<String> {
    let value = value.as_str()?;
    if value.len() != 36
        || !value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
    {
        return None;
    }
    Some(session_tag(value))
}

/// Claude reports independent per-message counts. Codex reports cumulative counters.
fn tokens(value: &Value, harness: Harness) -> Option<Tokens> {
    let input = value["input_tokens"].as_u64()?;
    let output = value["output_tokens"].as_u64()?;
    let cached_input = match harness {
        Harness::Codex => value["cached_input_tokens"].as_u64(),
        Harness::Claude => value["cache_read_input_tokens"].as_u64(),
    }
    .unwrap_or_default();
    let cache_creation = value["cache_creation_input_tokens"]
        .as_u64()
        .unwrap_or_default();
    let reasoning = value["reasoning_output_tokens"]
        .as_u64()
        .unwrap_or_default();
    let total = match harness {
        Harness::Codex => value["total_tokens"].as_u64()?,
        Harness::Claude => input
            .saturating_add(cached_input)
            .saturating_add(cache_creation)
            .saturating_add(output),
    };
    Some(Tokens {
        input,
        cached_input,
        cache_creation,
        output,
        reasoning,
        total,
    })
}

impl Cursor {
    /// Fold only named metadata, discarding the rest of the decoded line.
    pub(super) fn event(&mut self, row: &Value, harness: Harness) {
        let Some(at) = stamp(&row["timestamp"]).filter(|at| *at >= 0) else {
            return;
        };
        match harness {
            Harness::Codex => self.codex(row, at),
            Harness::Claude => self.claude(row, at),
        }
    }

    /// Codex provides the turn boundaries and a cumulative usage object.
    fn codex(&mut self, row: &Value, at: i64) {
        let body = &row["payload"];
        match codex_turn_marker(row) {
            Some(true) => self.turn_end = None,
            Some(false) => self.turn_end = Some(at),
            None => {}
        }
        match (row["type"].as_str(), body["type"].as_str()) {
            (Some("session_meta"), _) => {
                let Some(id) = id(&body["id"]) else { return };
                self.summary.id = id;
                self.summary.started = Some(stamp(&body["timestamp"]).unwrap_or(at));
                self.observe_checkout(&body["cwd"], &body["git"]["branch"]);
            }
            (Some("turn_context"), _) => {
                let model = observed_model(&body["model"]);
                merge_model(&mut self.summary.model, model.as_deref());
                self.turn_end = None;
            }
            (Some("event_msg"), Some("token_count")) => {
                if let Some(usage) = tokens(&body["info"]["total_token_usage"], Harness::Codex) {
                    if self
                        .summary
                        .tokens
                        .is_none_or(|prior| prior.total <= usage.total)
                    {
                        self.summary.tokens = Some(usage);
                    }
                }
            }
            _ => {}
        }
        self.summary.last = Some(self.summary.last.unwrap_or(at).max(at));
    }

    /// Track valid activity independently of usage, including subagent and progress events.
    fn claude(&mut self, row: &Value, at: i64) {
        let session = &row["sessionId"];
        if let Some(id) = id(session) {
            if !self.summary.id.is_empty() && self.summary.id != id {
                return;
            }
            self.summary.id = id;
        } else if self.summary.id.is_empty() || !session.is_null() {
            return;
        }
        self.summary.claude = true;
        self.summary.started = Some(self.summary.started.unwrap_or(at).min(at));
        self.summary.last = Some(self.summary.last.unwrap_or(at).max(at));
        self.observe_checkout(&row["cwd"], &row["gitBranch"]);
        let msg = &row["message"];
        if row["type"] != "assistant" {
            return;
        }
        if let Some((key, usage)) = msg["id"]
            .as_str()
            .zip(tokens(&msg["usage"], Harness::Claude))
        {
            let key = session_tag(key);
            let model = observed_model(&msg["model"]);
            let within_budget =
                self.claude_usage.len() < self.message_limit.unwrap_or(super::MAX_MESSAGES);
            use std::collections::btree_map::Entry;
            match self.claude_usage.entry(key) {
                Entry::Occupied(mut entry) => {
                    let prior = entry.get_mut();
                    if (usage.total, at) >= (prior.tokens.total, prior.at) {
                        prior.tokens = usage;
                        prior.at = at;
                        if model.is_some() {
                            prior.model = model;
                        }
                    }
                }
                Entry::Vacant(entry) if within_budget => {
                    entry.insert(Usage {
                        tokens: usage,
                        model,
                        at,
                    });
                }
                Entry::Vacant(_) => self.usage_limited = true,
            }
        }
    }

    /// Use captured checkout facts, preserving only the allowed branch and a bounded local path.
    fn observe_checkout(&mut self, cwd: &Value, branch: &Value) {
        if self.cwd.is_none() {
            self.cwd = cwd
                .as_str()
                .and_then(|path| LocalPath::new(path.into()).ok());
        }
        if self.recorded_branch.is_none() {
            if let Some(branch) = branch.as_str().filter(|text| !text.is_empty()) {
                let batch = branch_tag(branch);
                self.recorded_branch = Some(session_tag(branch));
                self.summary.branch = batch;
                self.summary.item = None;
                self.identified = false;
            }
        }
    }
}
