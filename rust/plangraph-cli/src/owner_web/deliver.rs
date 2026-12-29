//! A saved answer reaches the session that asked: one line in its pass folder. The Keeper
//! holds the answers and `owner-web.sent.json` what was sent. No words of an answer leave
//! the Keeper.
use super::notice::Findings;
use super::store::{self, Action, AnswerBody, Row};
use super::Config;
use crate::atomic;
use crate::fleet_msg::endpoint::Keeper;
use crate::fleet_msg::Failure;
use crate::pass::folder::{self, Folder};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use pg_worker_core::turn_budget::{role, safe_name};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long the owner can still change what was saved.
const GRACE: TimeDelta = TimeDelta::minutes(5);
/// How long a delivered line may stay unseen.
const UNTAKEN: TimeDelta = TimeDelta::minutes(35);
/// The time between two rounds of the service.
pub(super) const TICK: Duration = Duration::from_secs(30);
const KEEPER_LIMIT: Duration = Duration::from_secs(20);
const RECORD: &str = "owner-web.sent.json";

/// What was sent, and since when this is kept.
#[derive(Serialize, Deserialize)]
struct Record {
    since: DateTime<Utc>,
    /// By item key, for the latest save that was sent.
    sent: BTreeMap<String, Sent>,
}

#[derive(Serialize, Deserialize)]
struct Sent {
    seq: i64,
    /// The role of the asker; none where the line went to the overseer at once.
    to: Option<String>,
    /// The number of the line in the asker's events.
    line: usize,
    at: DateTime<Utc>,
    told: bool,
    taken: Option<DateTime<Utc>>,
}

/// The delivery of one service.
pub struct Delivery {
    folder: Folder,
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
            overseer: config.overseer_role.clone(),
            keeper: Keeper::direct(&config.keeper_url, &config.token),
            failed: Mutex::default(),
        })
    }

    /// Log changes in notice readiness without affecting delivery or saves.
    pub(super) fn report_notices(&self, previous: &mut Findings) {
        let current = Findings::read(&self.folder, &self.overseer);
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

    /// Under the lock of the record, so two services of one folder send nothing twice.
    fn round(&self, now: DateTime<Utc>) -> Result<(), String> {
        let file = self.folder.0.join(RECORD);
        let failed = |error: std::io::Error| format!("cannot keep what was sent: {error}");
        self.folder.create().map_err(failed)?;
        let _lock = atomic::lock_for(&file, KEEPER_LIMIT).map_err(failed)?;
        let write = |record: &Record| {
            let text = serde_json::to_vec(record).map_err(|error| error.to_string())?;
            atomic::write(&file, &text).map_err(failed)
        };
        let mut record = match self.record()? {
            Some(record) => record,
            None => {
                let record = Record {
                    since: now,
                    sent: BTreeMap::new(),
                };
                write(&record)?;
                record
            }
        };
        let deadline = Instant::now() + KEEPER_LIMIT;
        let answers =
            store::in_effect::<AnswerBody>(&self.keeper, None, Some(deadline)).map_err(said)?;
        for (key, row) in &answers.rows {
            let done = self.one(&mut record, row, now);
            // At once, so that a stop between two answers forgets none that was sent.
            if done == Ok(true) {
                write(&record)?;
            }
            self.note(key, done.map(drop));
        }
        Ok(())
    }

    fn record(&self) -> Result<Option<Record>, String> {
        match std::fs::read(self.folder.0.join(RECORD)) {
            Ok(text) => serde_json::from_slice(&text)
                .map(Some)
                .map_err(|error| format!("{RECORD} cannot be read: {error}")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("{RECORD} cannot be read: {error}")),
        }
    }

    /// Send an answer whose time has come, or follow what was sent of it; true where the
    /// record changed.
    fn one(
        &self,
        record: &mut Record,
        row: &Row<AnswerBody>,
        now: DateTime<Utc>,
    ) -> Result<bool, String> {
        if let Some(sent) = record.sent.get_mut(&row.key).filter(|s| s.seq == row.seq) {
            return self.follow_up(&row.key, sent, now);
        }
        let due = due(&row.body.at).ok_or("the time of the save cannot be read")?;
        if due <= record.since || now < due {
            return Ok(false);
        }
        let sent = self.send(&row.key, row.seq, now)?;
        record.sent.insert(row.key.clone(), sent);
        Ok(true)
    }

    /// The line to the asker, or with the reason to the overseer.
    fn send(&self, key: &str, seq: i64, now: DateTime<Utc>) -> Result<Sent, String> {
        let query = [("key", key), ("fmt", "json")].map(|(n, v)| (n.to_owned(), v.to_owned()));
        let item = self
            .keeper
            .get("show", &query, Some(KEEPER_LIMIT))
            .map_err(said)?;
        let asker = asker(&item);
        let to = asker.filter(|role| self.folder.knows(role));
        let why = match (asker, to) {
            (None, _) => Some("not delivered, the item names no asking session".to_owned()),
            (Some(role), None) => Some(format!(
                "not delivered, {role} has no pass folder on this computer"
            )),
            _ => None,
        };
        let role = to.unwrap_or(&self.overseer);
        let rest = line(key, seq, why.as_deref());
        let number = self.append(role, &rest, now)?;
        if blocked(&item) {
            self.folder
                .urgent_once(role, number, &folder::clock(now), &rest)
                .map_err(|error| format!("cannot write the urgent file of {role}: {error}"))?;
        }
        Ok(Sent {
            seq,
            to: to.map(str::to_owned),
            line: number,
            at: now,
            told: why.is_some(),
            taken: None,
        })
    }

    /// Taken once the asker's seen mark has passed the line; else the overseer is told once.
    fn follow_up(&self, key: &str, sent: &mut Sent, now: DateTime<Utc>) -> Result<bool, String> {
        let Some(role) = sent.to.as_deref().filter(|_| sent.taken.is_none()) else {
            return Ok(false);
        };
        let seen = self
            .folder
            .has_seen(role, sent.line)
            .map_err(|error| format!("cannot read the events of {role}: {error}"))?;
        if seen {
            sent.taken = Some(now);
        } else if !sent.told && now - sent.at >= UNTAKEN {
            let why = format!(
                "{role} has not taken it {} minutes after delivery",
                UNTAKEN.num_minutes()
            );
            let rest = line(key, sent.seq, Some(&why));
            self.append(&self.overseer, &rest, now)?;
            sent.told = true;
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    /// Add the line to the role's events once; its number there.
    fn append(&self, role: &str, rest: &str, now: DateTime<Utc>) -> Result<usize, String> {
        if !self.folder.knows(role) {
            return Err("the destination role has no usable pass listener".into());
        }
        folder::append_once(&self.folder.file(role, "events"), &folder::clock(now), rest)
            .map_err(|error| format!("cannot write the events of {role}: {error}"))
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
mod tests {
    use super::*;
    use std::fs;

    /// Only the listener can establish that the fallback destination is usable.
    #[test]
    fn an_unknown_overseer_cannot_be_registered_by_delivery() {
        let dir = tempfile::tempdir().unwrap();
        let example = include_str!("../../../../deploy/systemd/owner-web.toml.example");
        let config_file = dir.path().join("owner-web.toml");
        fs::write(&config_file, example).unwrap();
        let mut config = Config::read_settings(&config_file, dir.path()).unwrap();
        config.pass_dir = Some(dir.path().to_owned());
        let delivery = Delivery::new(&config).unwrap();
        let role = config.overseer_role.as_str();
        let append = || delivery.append(role, "fixture answer", Utc::now());
        assert!(append().is_err());
        assert!(!delivery.folder.file(role, "events").exists());
        let lock = fs::File::create(delivery.folder.file(role, "lock")).unwrap();
        lock.try_lock().unwrap();
        assert_eq!(append().unwrap(), 1);
        assert_eq!(append().unwrap(), 1);
        drop(lock);
        assert!(append().is_err());
    }
}
