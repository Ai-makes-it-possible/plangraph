//! What each request of the page does: what it asks to write, whether that may be written and
//! what the reply says. `store` holds the saved rows and the rules of an item.
use super::history::History;
use super::rights::Who;
use super::store::{
    body_bytes, check_choice, check_length, check_open, check_order, counting, in_effect,
    is_item_name, note_unreadable, question_digest, refuse, remaining, stored_digest, unknown,
    words, AnswerBody, Body, LaterBody, MoreBody, OrderBody, Reply, Row, BODY_MAX, ORDER_TO,
    SENDER,
};
use super::{lists, Config};
use crate::fleet_msg::endpoint::Keeper;
use crate::fleet_msg::{rows, Failure};
use chrono::{NaiveDate, SecondsFormat, Utc};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The time a 409 spends at most on asking whether the item changed.
const ASK_CHANGE: Duration = Duration::from_secs(1);
/// Of the time for the work, what the last look-up of a request and its reply keep for themselves.
pub(super) const REPLY_RESERVE: Duration = Duration::from_secs(1);

/// What the service keeps between requests.
pub(super) struct Memory {
    /// When each taken message was taken; this never changes, so it is asked for once.
    taken: Mutex<BTreeMap<i64, String>>,
    history: History,
}

impl Memory {
    pub fn new(history: History) -> Self {
        Self {
            taken: Mutex::default(),
            history,
        }
    }
}

/// The longest a request for the history waits for what is new.
const HISTORY_WAIT: Duration = Duration::from_secs(1);

/// 409 with the question as it is now, for the page to show in place of its own.
pub(super) fn changed(item: &Value) -> Reply {
    let question = json!({"title": item["title"], "description": item["description"],
        "choices": item["choices"]});
    Reply(
        409,
        json!({"saved": false, "changed": true, "reason": "the question has changed",
            "question": question}),
    )
}

/// The service's token makes this an id that nobody else can occupy.
fn message_id(token: &str, path: &str, request_id: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("{token}\n{path}\n{request_id}"))
    )
}

pub(super) fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, Reply> {
    serde_json::from_slice(body).map_err(|_| refuse(400, "the request is not in the expected form"))
}

fn check_request_id(id: &str) -> Result<(), Reply> {
    let uuid = id.len() == 36
        && id.bytes().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        });
    uuid.then_some(())
        .ok_or_else(|| refuse(400, "request_id is not a UUID"))
}

/// The row as the page sees it.
fn shown<B: Body>(row: &Row<B>) -> Value {
    let (login, at) = row.body.saved_by();
    json!({"value": row.body.value(), "login": login, "at": at, "seq": row.seq, "to": row.to,
        "delivery": row.delivery})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AnswerRequest {
    pub(super) request_id: String,
    pub(super) key: String,
    pub(super) options: Vec<String>,
    pub(super) text: String,
    pub(super) replaces: i64,
    pub(super) shown: String,
    /// The hash of the lift list the page showed, if it showed one.
    #[serde(default)]
    pub(super) lift_shown: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LaterRequest {
    request_id: String,
    key: String,
    day: String,
    replaces: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoreRequest {
    request_id: String,
    key: String,
    text: String,
    replaces: i64,
    shown: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrderRequest {
    request_id: String,
    order: Vec<String>,
    replaces: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UndoRequest {
    request_id: String,
    replaces: i64,
}

/// A day written `YYYY-MM-DD`.
fn is_day(day: &str) -> bool {
    NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .is_ok_and(|date| date.format("%Y-%m-%d").to_string() == day)
}

pub(super) fn check_digest(shown: &str) -> Result<(), Reply> {
    let digest = shown.len() == 64 && shown.bytes().all(|b| b.is_ascii_hexdigit());
    digest
        .then_some(())
        .ok_or_else(|| refuse(400, "shown is not a SHA-256 digest"))
}

/// The same reply without its addressee, for a row that nobody reads.
pub(super) fn shown_to_nobody(mut reply: Reply) -> Reply {
    if let Some(to) = reply.1.get_mut("to") {
        *to = Value::Null;
    }
    reply
}

/// The name in effect of an item that may have moved more than once.
fn now_named(moved: &BTreeMap<String, String>, name: &str) -> String {
    let mut name = name;
    for _ in 0..moved.len() {
        name = moved.get(name).map_or(name, String::as_str);
    }
    name.into()
}

fn used() -> Reply {
    refuse(409, "request_id was used for something else")
}

/// What one request asks to write, apart from its body.
pub(super) struct Write<'a> {
    pub(super) key: &'a str,
    pub(super) to: &'a str,
    pub(super) replaces: i64,
    /// The question of an answer that carries the hash of its lift list.
    pub(super) lift: Option<&'a Value>,
}

/// What is in effect for one key: `seq` 0 for nothing, no `row` for one that cannot be read.
struct Head<B> {
    seq: i64,
    row: Option<Row<B>>,
}

pub(super) struct Session<'a> {
    pub(super) config: &'a Config,
    pub(super) keeper: &'a Keeper,
    pub(super) memory: &'a Memory,
    pub(super) deadline: Instant,
    pub(super) login: &'a str,
}

impl Session<'_> {
    /// Whether the item takes this answer and is the question the page showed.
    pub(super) fn admitted(&self, item: &Value, request: &AnswerRequest) -> Result<(), Reply> {
        let refused = |reason| refuse(422, reason);
        check_open(item).map_err(refused)?;
        if request.shown != question_digest(item) {
            return Err(changed(item));
        }
        if self.login == self.config.owner_login {
            self.check_list(item, request.lift_shown.as_deref())?;
        } else if request.lift_shown.is_some() {
            return Err(changed(item));
        }
        check_choice(item, &request.options, &request.text).map_err(refused)
    }

    pub(super) fn get(&self, verb: &str, query: &[(&str, &str)]) -> Result<Value, Failure> {
        let query: Vec<_> = query
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        self.keeper
            .get(verb, &query, remaining(Some(self.deadline))?)
    }

    fn current<B: Body>(&self, key: &str) -> Result<Head<B>, Failure> {
        let filter = B::KEYED.then_some(key);
        let mut chains = in_effect::<B>(self.keeper, filter, Some(self.deadline))?;
        note_unreadable(&chains.unreadable);
        let chain = B::chain(key, self.login);
        Ok(Head {
            seq: chains.head(&chain),
            row: chains.rows.remove(&chain),
        })
    }

    /// The row with this message id: absent, or present and perhaps not one that counts.
    fn stored<B: Body>(&self, id: &str) -> Result<Option<Option<Row<B>>>, Failure> {
        let response = self.get("messages", &[("msg_id", id)])?;
        let own = rows(&response)?.iter().find(|row| row["msg_id"] == id);
        Ok(own.map(counting::<B>))
    }

    /// The item of a key or of an old name.
    fn item(&self, name: &str) -> Result<Value, Failure> {
        self.get("show", &[("key", name), ("fmt", "json")])
    }

    /// Whether a name of a request and the key of a stored row stand for one item. Only an
    /// old name needs the keeper, and one read of its old names resolves both, so a move
    /// between two reads cannot part them.
    fn one_item(&self, named: &str, stored: &str) -> Result<bool, Failure> {
        if named == stored {
            return Ok(true);
        }
        let moved = self.moved()?;
        Ok(now_named(&moved, named) == now_named(&moved, stored))
    }

    /// The old names of items, each with its new one.
    fn moved(&self) -> Result<BTreeMap<String, String>, Failure> {
        let list = self.get("aliases", &[("fmt", "json")])?;
        let none = || Failure::Transport("the keeper returned no old names".into());
        Ok(list
            .as_array()
            .ok_or_else(none)?
            .iter()
            .filter_map(|alias| {
                Some((alias["old"].as_str()?.into(), alias["new"].as_str()?.into()))
            })
            .collect())
    }

    /// 409 with the value in effect, for an answer also whether its item changed since.
    fn conflict<B: Body>(&self, current: Head<B>) -> Reply {
        let mut body = current
            .row
            .as_ref()
            .map_or_else(|| json!({"value": null, "seq": current.seq}), shown);
        body["saved"] = json!(false);
        body["reason"] = json!("another value is in effect");
        if current.row.is_none() && current.seq > 0 {
            body["unreadable"] = json!(true);
        }
        let asked = current
            .row
            .as_ref()
            .and_then(|row| Some((&row.key, row.body.asked()?)));
        // The 409 is known by now, so this may not delay it: left out when the keeper cannot say.
        if let Some((key, then)) = asked {
            let last = self.deadline.checked_sub(REPLY_RESERVE);
            let limit = last.map(|last| last.min(Instant::now() + ASK_CHANGE));
            // With no time left before the reserve, `items` asks nothing.
            if let Some(Ok(items)) = limit.map(|limit| self.items(limit)) {
                body["item_changed"] = json!(items.get(key) != Some(&then));
            }
        }
        Reply(409, body)
    }

    /// `saved: true` only for the row that is in effect.
    fn judge<B: Body>(&self, row: Row<B>) -> Result<Reply, Reply> {
        let current = self.current::<B>(&row.key)?;
        match &current.row {
            Some(held) if held.seq == row.seq => {
                let mut saved = shown(held);
                saved["saved"] = json!(true);
                Ok(Reply(200, saved))
            }
            _ => Err(self.conflict(current)),
        }
    }

    /// E7: the message id of a request.
    pub(super) fn id(&self, path: &str, request_id: &str) -> Result<String, Reply> {
        check_request_id(request_id)?;
        Ok(message_id(&self.config.token, path, request_id))
    }

    /// E7: the reply to a request whose id has a row already; `None` when it has none.
    /// `same` tells whether a stored row holds what was submitted.
    pub(super) fn repeat<B: Body>(
        &self,
        id: &str,
        same: &impl Fn(&Row<B>) -> Result<bool, Failure>,
    ) -> Result<Option<Reply>, Reply> {
        match self.stored::<B>(id)? {
            None => Ok(None),
            Some(Some(row)) if same(&row)? => self.judge(row).map(Some),
            Some(_) => Err(used()),
        }
    }

    /// The body to write, when the chain and the item allow it.
    fn prepare<B: Body>(
        &self,
        write: &Write,
        build: impl FnOnce(Option<Row<B>>) -> Result<B, Reply>,
    ) -> Result<(B, Value), Reply> {
        let current = self.current::<B>(write.key)?;
        if current.seq != write.replaces {
            return Err(self.conflict(current));
        }
        let body = build(current.row)?;
        let sent = serde_json::to_value(&body).expect("a message body is JSON");
        check_length(&body, &sent)?;
        Ok((body, sent))
    }

    /// E7 and E8 for a request without a row: write once and read back.
    pub(super) fn write<B: Body>(
        &self,
        id: &str,
        write: Write,
        same: impl Fn(&Row<B>) -> Result<bool, Failure>,
        build: impl FnOnce(Option<Row<B>>) -> Result<B, Reply>,
    ) -> Result<Reply, Reply> {
        let (body, sent) = match self.prepare(&write, build) {
            Ok(prepared) => prepared,
            // One write runs at a time, yet a keeper can store an append after the call for
            // it has ended. Such a row of this request answers before the refusal.
            Err(refusal @ Reply(409 | 422, _)) => {
                return self.repeat(id, &same)?.ok_or(refusal);
            }
            Err(failed) => return Err(failed),
        };
        let message = json!({"from": SENDER, "to": write.to, "trace_id": B::TRACE,
            "key": write.key, "body": sent, "msg_id": id});
        let limit = remaining(Some(self.deadline))?;
        let refused = match lists::post(self.keeper, write.lift, &message, limit) {
            Ok(_) => None,
            Err(Failure::Refused(reason)) => Some(reason),
            Err(lost) => return Err(lost.into()),
        };
        match (self.stored::<B>(id)?, refused) {
            // Two requests with one id can race; the keeper refuses the second writer.
            (Some(Some(row)), Some(_)) if same(&row)? => self.judge(row),
            (Some(_), Some(_)) => Err(used()),
            (None, Some(reason)) => Err(lists::refusal(write.lift, reason)),
            (Some(Some(row)), None)
                if row.to == write.to && row.key == write.key && row.body == body =>
            {
                self.judge(row)
            }
            (Some(_), None) => Err(refuse(502, "the stored message differs from what was sent")),
            (None, None) => Err(unknown()),
        }
    }

    /// `epoch` and question digest of every item now.
    pub(super) fn items(
        &self,
        deadline: Instant,
    ) -> Result<BTreeMap<String, (i64, String)>, Failure> {
        let limit = remaining(Some(deadline))?;
        let snapshot = self.keeper.get("snapshot", &[], limit)?;
        let items = snapshot["items"]
            .as_array()
            .ok_or_else(|| Failure::Transport("the keeper returned no items".into()))?;
        Ok(items
            .iter()
            .filter_map(|item| {
                let now = (item["epoch"].as_i64()?, stored_digest(item));
                Some((item["key"].as_str()?.to_owned(), now))
            })
            .collect())
    }

    /// Add to a row of the state when its receiver took it.
    fn say_taken<B: Body>(&self, answer: &mut Value, row: &Row<B>) {
        let at = if row.delivery == "confirmed" {
            self.taken_at(row.seq)
        } else {
            Ok(None)
        };
        answer["taken_known"] = json!(at.is_ok());
        answer["taken_at"] = json!(at.ok().flatten());
    }

    /// The time of the keeper's acknowledgement of a message; `Ok(None)` when it holds none,
    /// `Err` when it cannot be asked in the time left.
    fn taken_at(&self, seq: i64) -> Result<Option<String>, ()> {
        let kept =
            |times: std::sync::MutexGuard<'_, BTreeMap<i64, String>>| times.get(&seq).cloned();
        if let Some(at) = self.memory.taken.lock().ok().and_then(kept) {
            return Ok(Some(at));
        }
        // The state is worth more than this one time, so the lookup ends before its reserve.
        let spare = self
            .deadline
            .checked_duration_since(Instant::now() + REPLY_RESERVE)
            .filter(|spare| !spare.is_zero())
            .ok_or(())?;
        let query = [("trace_id".to_owned(), format!("ack:{seq}"))];
        let response = self
            .keeper
            .get("messages", &query, Some(spare))
            .map_err(drop)?;
        let ms = rows(&response)
            .map_err(drop)?
            .iter()
            .find(|row| row["to"] == "bus-ack" && row["body"]["ack"] == seq)
            .and_then(|row| row["ts"].as_i64());
        let Some(at) = ms.and_then(chrono::DateTime::from_timestamp_millis) else {
            return Ok(None);
        };
        let at = at.to_rfc3339_opts(SecondsFormat::Secs, true);
        if let Ok(mut times) = self.memory.taken.lock() {
            times.insert(seq, at.clone());
        }
        Ok(Some(at))
    }

    /// When the Keeper recorded the latest answer and cancellation of each item, and who did,
    /// under the keys in effect; `loading` while the first reading of its log runs.
    pub(super) fn history(&self) -> Result<Reply, Reply> {
        if self.login != self.config.owner_login {
            return Err(refuse(403, "the login is not the owner's"));
        }
        // Before the change log is asked for, so that its reading holds up no look-up.
        let moved = self.moved()?;
        let spare = self
            .deadline
            .saturating_duration_since(Instant::now() + REPLY_RESERVE);
        let held = self
            .memory
            .history
            .ends(HISTORY_WAIT.min(spare))
            .ok_or_else(|| Failure::Transport("cannot read the change log".into()))?;
        let mut latest: BTreeMap<String, BTreeMap<&str, (i64, Value)>> = BTreeMap::new();
        for (key, kinds) in held.ends {
            let item = latest.entry(now_named(&moved, &key)).or_default();
            for (kind, end) in kinds {
                if item.get(kind).is_none_or(|held| held.0 < end.0) {
                    item.insert(kind, end);
                }
            }
        }
        let items: Map<String, Value> = latest
            .into_iter()
            .map(|(key, kinds)| {
                let kinds = kinds
                    .into_iter()
                    .map(|(kind, end)| (kind.to_owned(), end.1));
                (key, Value::Object(kinds.collect()))
            })
            .collect();
        let mut reply = json!({"items": items});
        if let Some(at) = held.read_at {
            reply["read_at"] = json!(at);
        }
        if held.loading {
            reply["loading"] = json!(true);
        }
        if held.failed {
            reply["failed"] = json!(true);
        }
        Ok(Reply(200, reply))
    }

    /// Another login than the owner's gets the same fields, all empty.
    pub(super) fn state(&self, who: &Who) -> Result<Reply, Reply> {
        if self.login != self.config.owner_login {
            let order = json!({"order": [], "login": null, "at": null, "seq": 0});
            let state = json!({"can_write": false, "login": self.login, "answers": {},
                "order": order, "can_undo": false});
            let reader = matches!(who, Who::Reader(_));
            let profile = reader.then(|| self.read_profile()).flatten();
            return Ok(self.signed_in(who, Reply(200, state), profile));
        }
        let chains = in_effect::<AnswerBody>(self.keeper, None, Some(self.deadline))?;
        note_unreadable(&chains.unreadable);
        let later = in_effect::<LaterBody>(self.keeper, None, Some(self.deadline))?;
        note_unreadable(&later.unreadable);
        let more = in_effect::<MoreBody>(self.keeper, None, Some(self.deadline))?;
        note_unreadable(&more.unreadable);
        // What the reply cannot do without comes before the look-ups that may use all the time.
        let order = self.current::<OrderBody>("")?;
        let mut state = json!({"can_write": true, "login": self.login});
        self.show_lists(&mut state)?;
        let items = if chains.rows.is_empty() && more.rows.is_empty() {
            BTreeMap::new()
        } else {
            self.items(self.deadline)?
        };
        // Before the look-ups of a take, which may use all the time there is.
        let profile = self.read_profile();
        let unreadable: Vec<Value> = chains
            .hidden
            .iter()
            .map(|(key, seq)| json!({"key": key, "seq": seq}))
            .collect();
        let answers: Map<String, Value> = chains
            .rows
            .into_iter()
            .map(|(key, row)| {
                let changed = items.get(&key) != row.body.asked().as_ref();
                let mut answer = json!({"options": row.body.options, "labels": row.body.labels,
                    "text": row.body.text, "login": row.body.login, "at": row.body.at,
                    "seq": row.seq, "to": row.to, "delivery": row.delivery,
                    "item_changed": changed});
                self.say_taken(&mut answer, &row);
                (key, answer)
            })
            .collect();
        // Neither is an answer. A row that cannot be read still says which number to replace.
        let hidden = |seq: i64| json!({"seq": seq, "unreadable": true});
        let mut reminders: Map<String, Value> = later
            .hidden
            .into_iter()
            .map(|(key, seq)| (key, hidden(seq)))
            .collect();
        reminders.extend(later.rows.into_iter().map(|(key, row)| {
            let reminder = json!({"day": row.body.day, "at": row.body.at, "seq": row.seq});
            (key, reminder)
        }));
        let mut asked: Map<String, Value> = more
            .hidden
            .into_iter()
            .map(|(key, seq)| (key, hidden(seq)))
            .collect();
        for (key, row) in more.rows {
            if row.body.words.is_empty() {
                asked.insert(key, json!({"seq": row.seq, "withdrawn": true}));
                continue;
            }
            let changed =
                items.get(&key).map(|(_, digest)| digest) != Some(&row.body.question_sha256);
            let mut request = json!({"text": row.body.words, "login": row.body.login,
                "at": row.body.at, "seq": row.seq, "to": row.to, "delivery": row.delivery,
                "item_changed": changed});
            self.say_taken(&mut request, &row);
            asked.insert(key, request);
        }
        let can_undo = order.row.is_some();
        let order = match order.row {
            Some(row) => json!({"order": row.body.order, "login": row.body.login,
                "at": row.body.at, "seq": row.seq}),
            None => {
                let mut start = json!({"order": self.config.start_order, "login": null,
                    "at": null, "seq": order.seq});
                if order.seq > 0 {
                    start["unreadable"] = json!(true);
                }
                start
            }
        };
        state["answers"] = json!(answers);
        state["order"] = order;
        state["can_undo"] = json!(can_undo);
        if !unreadable.is_empty() {
            state["unreadable"] = json!(unreadable);
        }
        for (name, rows) in [("later", reminders), ("asked", asked)] {
            if !rows.is_empty() {
                state[name] = Value::Object(rows);
            }
        }
        Ok(self.signed_in(who, Reply(200, state), profile))
    }

    /// E5: after E7, read the item, which resolves an old name, and save under its key.
    pub(super) fn answer(&self, body: &[u8]) -> Result<Reply, Reply> {
        let request: AnswerRequest = parse(body)?;
        let id = self.id("/next/api/answer", &request.request_id)?;
        check_digest(&request.shown)?;
        let same = |row: &Row<AnswerBody>| {
            Ok(row.body.options == request.options
                && row.body.text == request.text
                && row.body.replaces == request.replaces
                && row.body.lift_sha256 == request.lift_shown
                && self.one_item(&request.key, &row.key)?)
        };
        if let Some(reply) = self.repeat(&id, &same)? {
            return Ok(reply);
        }
        let (item, key, epoch) = self.named(&request.key)?;
        let key = key.as_str();
        let write = Write {
            key,
            to: self.config.receiver(key),
            replaces: request.replaces,
            lift: request.lift_shown.is_some().then_some(&item),
        };
        self.write(&id, write, same, |_| {
            self.admitted(&item, &request)?;
            let mut body = AnswerBody {
                v: 1,
                kind: AnswerBody::KIND.into(),
                login: self.login.into(),
                at: now(),
                source: "web".into(),
                options: request.options.clone(),
                labels: words(&item, &request.options),
                text: request.text.clone(),
                replaces: request.replaces,
                epoch,
                question_sha256: stored_digest(&item),
                lift_sha256: request.lift_shown.clone(),
            };
            // The words may not cost an answer that the keeper takes without them.
            let whole = serde_json::to_value(&body).expect("a message body is JSON");
            if body_bytes(&whole) > BODY_MAX {
                body.labels.clear();
            }
            Ok(body)
        })
    }

    /// The item of a name of a request, with its key and epoch.
    pub(super) fn named(&self, name: &str) -> Result<(Value, String, i64), Reply> {
        if !is_item_name(name) {
            return Err(refuse(422, "no such item"));
        }
        let item = self.item(name)?;
        let (Some(key), Some(epoch)) = (item["key"].as_str(), item["epoch"].as_i64()) else {
            return Err(Failure::Transport("the keeper returned no item".into()).into());
        };
        let key = key.to_owned();
        Ok((item, key, epoch))
    }

    /// Set or take back a reminder; the item stays as it is.
    pub(super) fn later(&self, body: &[u8]) -> Result<Reply, Reply> {
        let request: LaterRequest = parse(body)?;
        let id = self.id("/next/api/later", &request.request_id)?;
        let same = |row: &Row<LaterBody>| {
            Ok(row.body.day == request.day
                && row.body.replaces == request.replaces
                && self.one_item(&request.key, &row.key)?)
        };
        if let Some(reply) = self.repeat(&id, &same)? {
            return Ok(reply);
        }
        let (item, key, _) = self.named(&request.key)?;
        let write = Write {
            key: &key,
            to: ORDER_TO,
            replaces: request.replaces,
            lift: None,
        };
        self.write(&id, write, same, |_| {
            // Taking back is open to any item, also one that was closed meanwhile.
            if !request.day.is_empty() {
                if !is_day(&request.day) {
                    return Err(refuse(422, "the day is not a day"));
                }
                check_open(&item).map_err(|reason| refuse(422, reason))?;
            }
            Ok(LaterBody {
                v: 1,
                kind: LaterBody::KIND.into(),
                login: self.login.into(),
                at: now(),
                source: "web".into(),
                day: request.day.clone(),
                replaces: request.replaces,
            })
        })
    }

    /// Ask for more information; the item stays as it is.
    pub(super) fn more(&self, body: &[u8]) -> Result<Reply, Reply> {
        let request: MoreRequest = parse(body)?;
        let id = self.id("/next/api/more", &request.request_id)?;
        check_digest(&request.shown)?;
        let same = |row: &Row<MoreBody>| {
            Ok(row.body.words == request.text
                && row.body.replaces == request.replaces
                && self.one_item(&request.key, &row.key)?)
        };
        if let Some(reply) = self.repeat(&id, &same)? {
            return Ok(reply);
        }
        let (item, key, epoch) = self.named(&request.key)?;
        let write = Write {
            key: &key,
            to: self.config.receiver(&key),
            replaces: request.replaces,
            lift: None,
        };
        self.write(&id, write, same, |current: Option<Row<MoreBody>>| {
            let refused = |reason| refuse(422, reason);
            // An empty text takes the request back, also of an item closed meanwhile.
            if request.text.is_empty() {
                if current.is_none_or(|row| row.body.words.is_empty()) {
                    return Err(refused("there is no request to take back"));
                }
            } else {
                if request.text.trim().is_empty() {
                    return Err(refused("write what you need to know"));
                }
                check_open(&item).map_err(refused)?;
                if request.shown != question_digest(&item) {
                    return Err(changed(&item));
                }
            }
            Ok(MoreBody {
                v: 1,
                kind: MoreBody::KIND.into(),
                login: self.login.into(),
                at: now(),
                source: "web".into(),
                words: request.text.clone(),
                replaces: request.replaces,
                epoch,
                question_sha256: stored_digest(&item),
            })
        })
    }

    fn order_body(
        &self,
        order: Vec<String>,
        replaces: i64,
        previous: Vec<String>,
        undo_of: Option<i64>,
    ) -> OrderBody {
        OrderBody {
            v: 1,
            kind: OrderBody::KIND.into(),
            login: self.login.into(),
            at: now(),
            source: "web".into(),
            order,
            replaces,
            previous,
            undo_of,
        }
    }

    pub(super) fn order(&self, body: &[u8]) -> Result<Reply, Reply> {
        let request: OrderRequest = parse(body)?;
        check_order(&request.order).map_err(|reason| refuse(422, reason))?;
        let id = self.id("/next/api/order", &request.request_id)?;
        let write = Write {
            key: "",
            to: ORDER_TO,
            replaces: request.replaces,
            lift: None,
        };
        let same = |row: &Row<OrderBody>| {
            Ok(row.body.undo_of.is_none()
                && row.body.order == request.order
                && row.body.replaces == request.replaces)
        };
        if let Some(reply) = self.repeat(&id, &same)? {
            return Ok(reply);
        }
        self.write(&id, write, same, |current| {
            let previous =
                current.map_or_else(|| self.config.start_order.clone(), |row| row.body.order);
            Ok(self.order_body(request.order.clone(), request.replaces, previous, None))
        })
    }

    /// Write the order that was in force before, as a new message.
    pub(super) fn undo(&self, body: &[u8]) -> Result<Reply, Reply> {
        let request: UndoRequest = parse(body)?;
        let id = self.id("/next/api/undo", &request.request_id)?;
        let write = Write {
            key: "",
            to: ORDER_TO,
            replaces: request.replaces,
            lift: None,
        };
        let same = |row: &Row<OrderBody>| {
            Ok(row.body.undo_of.is_some() && row.body.replaces == request.replaces)
        };
        if let Some(reply) = self.repeat(&id, &same)? {
            return Ok(reply);
        }
        self.write(&id, write, same, |current| {
            let current = current.ok_or_else(|| refuse(422, "there is no saved order to undo"))?;
            let (order, previous) = (current.body.previous, current.body.order);
            Ok(self.order_body(order, request.replaces, previous, Some(current.seq)))
        })
    }
}

pub(super) fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}
