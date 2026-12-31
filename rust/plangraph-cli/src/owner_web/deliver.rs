//! A saved answer reaches the session that asked: one line in its pass folder. The Keeper
//! holds the answers and `owner-web.sent.json` what was sent. No words of an answer leave
//! the Keeper.
use super::notice::Findings;
use super::store::{self, Action, AnswerBody, Row};
use super::Config;
use crate::atomic;
use crate::fleet_msg::endpoint::Keeper;
use crate::fleet_msg::Failure;
use crate::pass::folder::Folder;
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use pg_worker_core::turn_budget::{role, safe_name};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[path = "deliver_record.rs"]
mod deliver_record;
#[path = "deliver_route.rs"]
mod deliver_route;
pub(super) use deliver_record::History;
use deliver_record::{read_record, write_local, Record, Route, Sent, RECORD};

/// How long the owner can still change what was saved.
const GRACE: TimeDelta = TimeDelta::minutes(5);
/// How long a delivered line may stay unseen.
const UNTAKEN: TimeDelta = TimeDelta::minutes(35);
/// The time between two rounds of the service.
pub(super) const TICK: Duration = Duration::from_secs(30);
const KEEPER_LIMIT: Duration = Duration::from_secs(20);

/// The delivery of one service.
pub struct Delivery {
    folder: Folder,
    history: History,
    overseer: String,
    keeper: Keeper,
    /// What failed last and was logged.
    failed: Mutex<BTreeSet<String>>,
}

impl Delivery {
    /// None where the settings name no pass folder.
    pub fn new(config: &Config) -> Option<Self> {
        Some(Self {
            folder: Folder(config.pass_dir.clone()?),
            history: History::new(config),
            overseer: config.overseer_role.clone(),
            keeper: Keeper::direct(&config.keeper_url, &config.token),
            failed: Mutex::default(),
        })
    }

    /// Log changes in notice readiness without affecting delivery or saves.
    pub(super) fn report_notices(&self, previous: &mut Findings) {
        let current = Findings::read(&self.folder, &self.overseer, &self.history);
        for change in current.changes_since(*previous) {
            eprintln!("owner-web: {change}");
        }
        *previous = current;
    }

    /// One round at `now`. What fails is logged once and tried again in the next round.
    pub fn tick(&self, now: DateTime<Utc>) {
        let done = self.round(now);
        self.note("delivery", done);
    }

    fn note(&self, what: &str, done: Result<(), String>) {
        let mut failed = self
            .failed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match done {
            Ok(()) => {
                failed.remove(what);
            }
            Err(error) => {
                if failed.insert(what.into()) {
                    eprintln!("owner-web: {what}: {error}");
                }
            }
        }
    }

    /// Hold the ledger lock throughout a round and serialise changes to its location.
    fn round(&self, now: DateTime<Utc>) -> Result<(), String> {
        let history_lock = self.history.lock();
        if matches!(&history_lock, Err(error) if error.kind() == io::ErrorKind::WouldBlock) {
            return Err("notice history is busy".into());
        }
        let file = self.folder.0.join(RECORD);
        let failed = |error: io::Error| format!("cannot keep what was sent: {error}");
        let _lock = match self
            .folder
            .create()
            .and_then(|()| atomic::lock_for(&file, KEEPER_LIMIT))
        {
            Ok(lock) => lock,
            Err(error) => {
                if history_lock.is_ok() {
                    self.note(
                        "notice history",
                        self.history
                            .remember_cutoff(&self.folder, now)
                            .map_err(|error| error.to_string()),
                    );
                }
                return Err(failed(error));
            }
        };
        let mut record = self
            .history
            .load(&self.folder, now, history_lock.is_ok())
            .map_err(failed)?;
        if self.record()?.as_ref() != Some(&record) {
            write_local(&file, &record).map_err(failed)?;
        }
        let history = match &history_lock {
            Ok(_) => self.history.remember(&self.folder, record.since),
            Err(error) => Err(io::Error::other(error.to_string())),
        };
        self.note("notice history", history.map_err(|error| error.to_string()));
        let deadline = Instant::now() + KEEPER_LIMIT;
        let answers =
            store::in_effect::<AnswerBody>(&self.keeper, None, Some(deadline)).map_err(said)?;
        for (key, row) in &answers.rows {
            let done = self.one(&file, &mut record, row, now);
            // At once, so that a stop between two answers forgets none that was sent.
            if done == Ok(true) {
                write_local(&file, &record).map_err(failed)?;
            }
            self.note(key, done.map(drop));
        }
        Ok(())
    }

    /// Read the current folder's delivery ledger.
    fn record(&self) -> Result<Option<Record>, String> {
        read_record(&self.folder.0).map_err(|error| format!("{RECORD} cannot be read: {error}"))
    }

    /// Send an answer whose time has come, or follow what was sent of it; true where the
    /// record changed.
    fn one(
        &self,
        file: &Path,
        record: &mut Record,
        row: &Row<AnswerBody>,
        now: DateTime<Utc>,
    ) -> Result<bool, String> {
        let mut retry_fallback = false;
        if let Some(sent) = record.sent.get_mut(&row.key) {
            if sent.seq == row.seq {
                retry_fallback = sent.needs_fallback_receipt()
                    && (sent.unverified_legacy_fallback()
                        || sent
                            .fallback
                            .as_ref()
                            .is_some_and(|route| self.fallback_moved(route)));
                match self.follow_up(&row.key, sent, now) {
                    Ok(true) => {
                        if record
                            .pending
                            .get(&row.key)
                            .is_some_and(|route| route.seq == row.seq)
                        {
                            record.pending.remove(&row.key);
                        }
                        return Ok(true);
                    }
                    result if !retry_fallback => return result,
                    _ => {}
                }
            }
            if sent.seq > row.seq {
                return Ok(false);
            }
        }
        match record.pending.get(&row.key).map(|route| route.seq) {
            Some(seq) if seq > row.seq => return Ok(false),
            Some(seq) if seq == row.seq => {}
            _ => {
                if !retry_fallback {
                    let due = due(&row.body.at).ok_or("the time of the save cannot be read")?;
                    if due <= record.since || now < due {
                        return Ok(false);
                    }
                }
                let route = self.select(&row.key, row.seq)?;
                record.pending.insert(row.key.clone(), route);
                write_local(file, record)
                    .map_err(|error| format!("cannot reserve notice: {error}"))?;
            }
        }
        let sent = self.send(file, record, &row.key, now)?;
        record.pending.remove(&row.key);
        record.sent.insert(row.key.clone(), sent);
        Ok(true)
    }

    /// Add to the owner's reply how far the answers got.
    pub(super) fn say(&self, action: Action, reply: &mut Value) {
        match action {
            Action::State => reply["sent"] = self.sent(&reply["answers"]).into(),
            // So the page says "saved" before its next read of the state.
            Action::Answer if reply["saved"] == true => {
                reply["sent"] = json!({"seq": reply["seq"], "state": "saved"});
            }
            _ => {}
        }
    }

    /// By key, how far each of these answers in effect got; nothing of one that is not sent.
    fn sent(&self, answers: &Value) -> Map<String, Value> {
        let record = self.record();
        let Ok(Some(record)) = record else {
            self.note("the state of what was sent", record.map(drop));
            return Map::new();
        };
        let time = |at: DateTime<Utc>| at.to_rfc3339_opts(SecondsFormat::Secs, true);
        let each = |(key, answer): (&String, &Value)| {
            let seq = answer["seq"].as_i64()?;
            let state = match record.sent.get(key).filter(|sent| sent.seq == seq) {
                Some(Sent {
                    to: Some(to),
                    taken: Some(at),
                    ..
                }) => json!({"seq": seq, "state": "taken", "to": to, "at": time(*at)}),
                Some(Sent {
                    to: Some(to),
                    told: false,
                    at,
                    ..
                }) => json!({"seq": seq, "state": "delivered", "to": to, "at": time(*at)}),
                Some(sent) if sent.needs_fallback_receipt() => {
                    json!({"seq": seq, "state": "saved"})
                }
                Some(_) => json!({"seq": seq, "state": "overseer"}),
                None if due(answer["at"].as_str()?)? > record.since => {
                    json!({"seq": seq, "state": "saved"})
                }
                None => return None,
            };
            Some((key.clone(), state))
        };
        answers
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(each)
            .collect()
    }
}

/// When what was saved at this time is sent.
fn due(saved: &str) -> Option<DateTime<Utc>> {
    Some(DateTime::parse_from_rfc3339(saved).ok()?.to_utc() + GRACE)
}

fn said(failure: Failure) -> String {
    match failure {
        Failure::Refused(reason) | Failure::Transport(reason) => reason,
    }
}

/// The role that asked: the item's `owner` without the counter of the session.
fn asker(item: &Value) -> Option<&str> {
    let name = role(item["owner"].as_str()?);
    (safe_name(name) && !["owner", "operator"].contains(&name)).then_some(name)
}

/// What the item says waits for the answer: `choices.blocks`, without it `unblocks`.
fn blocked(item: &Value) -> bool {
    match item["choices"]["blocks"]
        .as_str()
        .map(str::trim)
        .filter(|blocks| !blocks.is_empty())
    {
        Some(blocks) => !blocks.to_ascii_lowercase().starts_with("nothing"),
        None => item["unblocks"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
    }
}

/// The line: the key and the command that reads the answer.
fn line(key: &str, seq: i64, why: Option<&str>) -> String {
    let why = why.map(|why| format!("{why}; ")).unwrap_or_default();
    format!("owner answer {key} #{seq}: {why}read it with: plangraph owner answers --key {key}")
}

#[cfg(test)]
#[path = "deliver_tests.rs"]
mod tests;
