//! The store is the keeper table `messages`. Here: what a saved row is, which row is in
//! effect and what each request of the page does. The doors in `serve` come first.
use super::Config;
use crate::fleet_msg::endpoint::Keeper;
use crate::fleet_msg::{rows, Failure};
use chrono::{SecondsFormat, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// The only principal whose rows count; it names itself as the sender.
const SENDER: &str = "owner-web";
/// The order's addressee, a name without a session.
const ORDER_TO: &str = "owner-log";
const TEXT_MAX: usize = 2000;
const BODY_MAX: usize = 4096;
/// Rows of one `messages` response of the keeper.
const PAGE: usize = 1000;
/// The time a 409 spends at most on asking whether the item changed.
const ASK_CHANGE: Duration = Duration::from_secs(1);
/// Of the time for the work, what the last look-up of a request and its reply keep for themselves.
const REPLY_RESERVE: Duration = Duration::from_secs(1);

pub(super) enum Action {
    State,
    Answer,
    Order,
    Undo,
}

/// An HTTP status and its JSON body.
pub(super) struct Reply(pub u16, pub Value);

pub(super) fn refuse(status: u16, reason: &str) -> Reply {
    Reply(status, json!({"saved": false, "reason": reason}))
}

/// The write may or may not be stored; the page repeats the identical request.
pub(super) fn unknown() -> Reply {
    Reply(504, json!({"saved": false, "unknown": true}))
}

impl From<Failure> for Reply {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Refused(reason) => {
                eprintln!("owner-web: the keeper refused: {reason}");
                refuse(502, &reason)
            }
            Failure::Transport(reason) => {
                eprintln!("owner-web: {reason}");
                unknown()
            }
        }
    }
}

/// A message body of version 1. A body with any other set of fields is not read.
pub(super) trait Body: Serialize + DeserializeOwned + PartialEq {
    const TRACE: &'static str;
    const KIND: &'static str;
    /// Answers chain per item key; the order has one chain under the empty key.
    const KEYED: bool;
    /// `v`, `kind` and `source`.
    fn header(&self) -> (u8, &str, &str);
    fn replaces(&self) -> i64;
    fn value(&self) -> Value;
    /// `login` and `at`.
    fn saved_by(&self) -> (&str, &str);
    fn text(&self) -> &str {
        ""
    }
    /// The item's `epoch` and question digest when this was saved; an order is about no item.
    fn asked(&self) -> Option<(i64, String)> {
        None
    }
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct AnswerBody {
    v: u8,
    kind: String,
    login: String,
    at: String,
    source: String,
    options: Vec<String>,
    /// The words of `options` as the item had them; absent with none chosen and in older rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    labels: Vec<String>,
    text: String,
    replaces: i64,
    epoch: i64,
    question_sha256: String,
}

impl Body for AnswerBody {
    const TRACE: &'static str = "owner-answer";
    const KIND: &'static str = "answer";
    const KEYED: bool = true;
    fn header(&self) -> (u8, &str, &str) {
        (self.v, &self.kind, &self.source)
    }
    fn replaces(&self) -> i64 {
        self.replaces
    }
    fn value(&self) -> Value {
        json!({"options": self.options, "labels": self.labels, "text": self.text})
    }
    fn saved_by(&self) -> (&str, &str) {
        (&self.login, &self.at)
    }
    fn text(&self) -> &str {
        &self.text
    }
    fn asked(&self) -> Option<(i64, String)> {
        Some((self.epoch, self.question_sha256.clone()))
    }
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct OrderBody {
    v: u8,
    kind: String,
    login: String,
    at: String,
    source: String,
    order: Vec<String>,
    replaces: i64,
    previous: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    undo_of: Option<i64>,
}

impl Body for OrderBody {
    const TRACE: &'static str = "owner-order";
    const KIND: &'static str = "order";
    const KEYED: bool = false;
    fn header(&self) -> (u8, &str, &str) {
        (self.v, &self.kind, &self.source)
    }
    fn replaces(&self) -> i64 {
        self.replaces
    }
    fn value(&self) -> Value {
        json!(self.order)
    }
    fn saved_by(&self) -> (&str, &str) {
        (&self.login, &self.at)
    }
}

pub(super) struct Row<B> {
    pub seq: i64,
    pub key: String,
    pub to: String,
    pub delivery: String,
    pub body: B,
}

/// A row is the owner's channel's only when the keeper authenticated the service (`posted_by`)
/// and the service named itself (`from`).
fn of_owner<B: Body>(row: &Value) -> bool {
    row["posted_by"] == SENDER && row["from"] == SENDER && row["trace_id"] == B::TRACE
}

/// A row of the channel counts only when its body is exactly version 1. `None` for every other.
fn counting<B: Body>(row: &Value) -> Option<Row<B>> {
    if !of_owner::<B>(row) {
        return None;
    }
    let body = B::deserialize(&row["body"]).ok()?;
    let key = row["key"].as_str()?;
    if body.header() != (1, B::KIND, "web") || key.is_empty() == B::KEYED {
        return None;
    }
    Some(Row {
        seq: row["seq"].as_i64()?,
        key: key.into(),
        to: row["to"].as_str()?.into(),
        delivery: row["delivery"].as_str()?.into(),
        body,
    })
}

/// The time left for one keeper call; `None` keeps the client's own limit.
fn remaining(deadline: Option<Instant>) -> Result<Option<Duration>, Failure> {
    let Some(deadline) = deadline else {
        return Ok(None);
    };
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .map(Some)
        .ok_or_else(|| Failure::Transport("no time left for the keeper".into()))
}

/// What the rows of one kind say, for the service and the commands.
pub(super) struct Chains<B> {
    /// The row in effect by key.
    pub rows: BTreeMap<String, Row<B>>,
    /// The keys whose row in effect this program cannot read, with its number.
    pub hidden: BTreeMap<String, i64>,
    /// Every row of the channel that this program cannot read, as `{seq, key}`.
    pub unreadable: Vec<Value>,
}

impl<B: Body> Chains<B> {
    /// The number of the row in effect, read or not; 0 for none.
    pub fn head(&self, key: &str) -> i64 {
        let read = self.rows.get(key).map(|row| row.seq);
        read.or_else(|| self.hidden.get(key).copied()).unwrap_or(0)
    }

    /// A row takes effect only when it replaces the row in effect before it, so a late or
    /// second write changes nothing.
    fn take(&mut self, row: Row<B>, took: &mut impl FnMut(&Row<B>)) {
        if row.body.replaces() == self.head(&row.key) {
            took(&row);
            self.hidden.remove(&row.key);
            self.rows.insert(row.key.clone(), row);
        }
    }

    /// A row that cannot be read may have replaced the row in effect, unless it names another.
    fn cannot_read(&mut self, row: &Value, seq: i64) {
        let key = row["key"].as_str().unwrap_or_default();
        self.unreadable.push(json!({"seq": seq, "key": key}));
        let chain = if B::KEYED { key } else { "" };
        let replaced = row["body"]["replaces"].as_i64();
        if (B::KEYED && chain.is_empty()) || replaced.is_some_and(|old| old != self.head(chain)) {
            return;
        }
        self.rows.remove(chain);
        self.hidden.insert(chain.into(), seq);
    }
}

pub(super) fn in_effect<B: Body>(
    keeper: &Keeper,
    key: Option<&str>,
    deadline: Option<Instant>,
) -> Result<Chains<B>, Failure> {
    follow(keeper, key, deadline, |_| {})
}

/// `in_effect`, telling `took` each row that takes effect, oldest first.
fn follow<B: Body>(
    keeper: &Keeper,
    key: Option<&str>,
    deadline: Option<Instant>,
    mut took: impl FnMut(&Row<B>),
) -> Result<Chains<B>, Failure> {
    let mut chains = Chains {
        rows: BTreeMap::new(),
        hidden: BTreeMap::new(),
        unreadable: Vec::new(),
    };
    let mut since = 0;
    loop {
        let mut query = vec![
            ("trace_id".to_owned(), B::TRACE.to_owned()),
            ("since".to_owned(), since.to_string()),
        ];
        query.extend(key.map(|key| ("key".to_owned(), key.to_owned())));
        let response = keeper.get("messages", &query, remaining(deadline)?)?;
        let page = rows(&response)?;
        for value in page {
            since = value["seq"]
                .as_i64()
                .filter(|seq| *seq > since)
                .ok_or_else(|| Failure::Transport("the message cursor did not advance".into()))?;
            match counting::<B>(value) {
                Some(row) => chains.take(row, &mut took),
                None if of_owner::<B>(value) => chains.cannot_read(value, since),
                None => {}
            }
        }
        if page.len() < PAGE {
            return Ok(chains);
        }
    }
}

/// What a reader says of a row that it cannot read.
pub(super) fn unreadable_line(row: &Value) -> String {
    let key = row["key"].as_str().filter(|key| !key.is_empty());
    let key: String = key
        .unwrap_or("order")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    format!(
        "#{} {key}: written by a newer program, update this one",
        row["seq"]
    )
}

/// The service names such a row in its journal.
fn note_unreadable(rows: &[Value]) {
    for row in rows {
        eprintln!("owner-web: {}", unreadable_line(row));
    }
}

/// The bytes the keeper counts: the length of Python's `json.dumps`, which writes every
/// character outside ASCII as one or two `\uXXXX`.
pub fn body_bytes(value: &Value) -> usize {
    let text = |text: &str| 2 + text.chars().map(character_bytes).sum::<usize>();
    let commas = |count: usize| 2 * count.saturating_sub(1);
    match value {
        Value::String(value) => text(value),
        Value::Array(values) => {
            2 + commas(values.len()) + values.iter().map(body_bytes).sum::<usize>()
        }
        Value::Object(fields) => {
            let field = |(name, value): (&String, &Value)| text(name) + 2 + body_bytes(value);
            2 + commas(fields.len()) + fields.iter().map(field).sum::<usize>()
        }
        other => other.to_string().len(),
    }
}

fn character_bytes(character: char) -> usize {
    match character {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        ' '..='~' => 1,
        other => 6 * other.len_utf16(),
    }
}

/// Refuse a too long text with the number of characters that must go; nothing is cut.
fn check_length<B: Body>(body: &B, sent: &Value) -> Result<(), Reply> {
    let mut over = body_bytes(sent).saturating_sub(BODY_MAX);
    let mut surplus = 0;
    for character in body.text().chars().rev() {
        if over == 0 {
            break;
        }
        over = over.saturating_sub(character_bytes(character));
        surplus += 1;
    }
    if over > 0 {
        return Err(refuse(422, "the message is too long to store"));
    }
    match surplus.max(body.text().chars().count().saturating_sub(TEXT_MAX)) {
        0 => Ok(()),
        count => Err(refuse(
            422,
            &format!("characters too many in the text: {count}"),
        )),
    }
}

/// E5: whether an item allows several answers. The field wins when it exists; the keeper
/// stores none, so one line of the block `Decision parts:` of the description says it. The
/// block ends at the first blank line; a second heading leaves the setting missing.
fn several_answers(item: &Value) -> bool {
    let field = &item["choices"]["multiple"];
    if !field.is_null() {
        return field == true;
    }
    let description = item["description"].as_str().unwrap_or_default();
    let lines: Vec<&str> = description.lines().map(str::trim).collect();
    let mut headings = (0..lines.len()).filter(|at| lines[*at] == "Decision parts:");
    let (Some(at), None) = (headings.next(), headings.next()) else {
        return false;
    };
    let mut values = lines[at + 1..]
        .iter()
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.strip_prefix("Several answers:"));
    values.next().map(str::trim) == Some("yes") && values.next().is_none()
}

/// The form of an item key or of an old name of an item.
fn is_item_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// E5: whether an item takes an answer at all.
fn check_open(item: &Value) -> Result<(), &'static str> {
    let state = item["state"].as_str().unwrap_or_default();
    if !["open", "claimed", "in_review"].contains(&state) {
        return Err("the item is closed");
    }
    if item["waits_on_operator"] != true {
        return Err("the item does not wait for the owner");
    }
    if item["kind"] == "decision" {
        return Err("a decision record takes no answer");
    }
    Ok(())
}

/// The words of the chosen options of an item that `check_choice` admits them for.
fn words(item: &Value, options: &[String]) -> Vec<String> {
    let offered = item["choices"]["options"].as_array();
    options
        .iter()
        .map(|id| {
            let mut offered = offered.into_iter().flatten();
            match offered.find(|option| option["id"] == id.as_str()) {
                Some(option) => option["label"].as_str().unwrap_or_default().into(),
                // Only `done` of a task without options is admitted unoffered.
                None => "Done".into(),
            }
        })
        .collect()
}

/// E5: which answer an item takes.
fn check_choice(item: &Value, options: &[String], text: &str) -> Result<(), &'static str> {
    if options.iter().collect::<BTreeSet<_>>().len() != options.len() {
        return Err("an option is chosen twice");
    }
    let offered: Vec<&str> = item["choices"]["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|option| option["id"].as_str())
        .collect();
    let done = offered.is_empty() && item["kind"] == "operator_task" && options == ["done"];
    if !done && !options.iter().all(|id| offered.contains(&id.as_str())) {
        return Err("the item has no such option");
    }
    if options.len() > 1 && !several_answers(item) {
        return Err("the item takes one option");
    }
    if options.is_empty() && text.trim().is_empty() {
        return Err("choose an option or write a text");
    }
    Ok(())
}

/// E6: 1 to 100 distinct project keys.
pub(super) fn check_order(order: &[String]) -> Result<(), &'static str> {
    let project = |key: &String| {
        key.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
    };
    if !(1..=100).contains(&order.len()) {
        Err("an order holds 1 to 100 projects")
    } else if !order.iter().all(project) {
        Err("a project key is not valid")
    } else if order.iter().collect::<BTreeSet<_>>().len() != order.len() {
        Err("a project is listed twice")
    } else {
        Ok(())
    }
}

/// The digest a stored answer keeps of its question, to see later whether it changed: title,
/// description, choices and whether several answers are allowed.
fn stored_digest(item: &Value) -> String {
    let several = several_answers(item);
    let mut sorted = json!([item["title"], item["description"], item["choices"], several]);
    sorted.sort_all_objects();
    format!("{:x}", Sha256::digest(sorted.to_string()))
}

/// The digest of what a page showed of a question: the raw values of the item, a missing
/// one as the empty text, joined by U+001F. The page computes the same.
pub fn question_digest(item: &Value) -> String {
    let choices = &item["choices"];
    let mut parts = vec![&item["title"], &item["description"], &choices["default"]];
    for option in choices["options"].as_array().into_iter().flatten() {
        parts.extend([&option["id"], &option["label"], &option["consequence"]]);
    }
    let parts: Vec<&str> = parts
        .into_iter()
        .map(|part| part.as_str().unwrap_or_default())
        .collect();
    format!("{:x}", Sha256::digest(parts.join("\u{1f}")))
}

/// 409 with the question as it is now, for the page to show in place of its own.
fn changed(item: &Value) -> Reply {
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

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, Reply> {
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
struct AnswerRequest {
    request_id: String,
    key: String,
    options: Vec<String>,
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

fn used() -> Reply {
    refuse(409, "request_id was used for something else")
}

/// What one request asks to write, apart from its body.
struct Write<'a> {
    key: &'a str,
    to: &'a str,
    replaces: i64,
}

/// What is in effect for one key: `seq` 0 for nothing, no `row` for one that cannot be read.
struct Head<B> {
    seq: i64,
    row: Option<Row<B>>,
}

struct Session<'a> {
    config: &'a Config,
    keeper: &'a Keeper,
    deadline: Instant,
    login: &'a str,
}

impl Session<'_> {
    fn get(&self, verb: &str, query: &[(&str, &str)]) -> Result<Value, Failure> {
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
        Ok(Head {
            seq: chains.head(key),
            row: chains.rows.remove(key),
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
        let list = self.get("aliases", &[("fmt", "json")])?;
        let moved: BTreeMap<&str, &str> = list
            .as_array()
            .ok_or_else(|| Failure::Transport("the keeper returned no old names".into()))?
            .iter()
            .filter_map(|alias| Some((alias["old"].as_str()?, alias["new"].as_str()?)))
            .collect();
        let now = |mut name| {
            for _ in 0..moved.len() {
                name = moved.get(name).copied().unwrap_or(name);
            }
            name
        };
        Ok(now(named) == now(stored))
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
    fn id(&self, path: &str, request_id: &str) -> Result<String, Reply> {
        check_request_id(request_id)?;
        Ok(message_id(&self.config.token, path, request_id))
    }

    /// E7: the reply to a request whose id has a row already; `None` when it has none.
    /// `same` tells whether a stored row holds what was submitted.
    fn repeat<B: Body>(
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
    fn write<B: Body>(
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
        let refused = match self.keeper.post("post_message", &message, limit) {
            Ok(_) => None,
            Err(Failure::Refused(reason)) => Some(reason),
            Err(lost) => return Err(lost.into()),
        };
        match (self.stored::<B>(id)?, refused) {
            // Two requests with one id can race; the keeper refuses the second writer.
            (Some(Some(row)), Some(_)) if same(&row)? => self.judge(row),
            (Some(_), Some(_)) => Err(used()),
            (None, Some(reason)) => Err(Failure::Refused(reason).into()),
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
    fn items(&self, deadline: Instant) -> Result<BTreeMap<String, (i64, String)>, Failure> {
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

    /// Another login than the owner's gets the same fields, all empty.
    fn state(&self) -> Result<Reply, Reply> {
        if self.login != self.config.owner_login {
            let order = json!({"order": [], "login": null, "at": null, "seq": 0});
            return Ok(Reply(
                200,
                json!({"can_write": false, "login": self.login, "answers": {}, "order": order,
                    "can_undo": false}),
            ));
        }
        let chains = in_effect::<AnswerBody>(self.keeper, None, Some(self.deadline))?;
        note_unreadable(&chains.unreadable);
        let items = if chains.rows.is_empty() {
            BTreeMap::new()
        } else {
            self.items(self.deadline)?
        };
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
                let answer = json!({"options": row.body.options, "labels": row.body.labels,
                    "text": row.body.text, "login": row.body.login, "at": row.body.at,
                    "seq": row.seq, "to": row.to, "delivery": row.delivery,
                    "item_changed": changed});
                (key, answer)
            })
            .collect();
        let order = self.current::<OrderBody>("")?;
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
        let mut state = json!({"can_write": true, "login": self.login,
            "answers": answers, "order": order, "can_undo": can_undo});
        if !unreadable.is_empty() {
            state["unreadable"] = json!(unreadable);
        }
        Ok(Reply(200, state))
    }

    /// E5: after E7, read the item, which resolves an old name, and save under its key.
    fn answer(&self, body: &[u8]) -> Result<Reply, Reply> {
        let request: AnswerRequest = parse(body)?;
        let id = self.id("/next/api/answer", &request.request_id)?;
        if request.shown.len() != 64 || !request.shown.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(refuse(400, "shown is not a SHA-256 digest"));
        }
        let same = |row: &Row<AnswerBody>| {
            Ok(row.body.options == request.options
                && row.body.text == request.text
                && row.body.replaces == request.replaces
                && self.one_item(&request.key, &row.key)?)
        };
        if let Some(reply) = self.repeat(&id, &same)? {
            return Ok(reply);
        }
        if !is_item_name(&request.key) {
            return Err(refuse(422, "no such item"));
        }
        let item = self.item(&request.key)?;
        let (Some(key), Some(epoch)) = (item["key"].as_str(), item["epoch"].as_i64()) else {
            return Err(Failure::Transport("the keeper returned no item".into()).into());
        };
        let write = Write {
            key,
            to: self.config.receiver(key),
            replaces: request.replaces,
        };
        self.write(&id, write, same, |_| {
            let refused = |reason| refuse(422, reason);
            check_open(&item).map_err(refused)?;
            if request.shown != question_digest(&item) {
                return Err(changed(&item));
            }
            check_choice(&item, &request.options, &request.text).map_err(refused)?;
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
            };
            // The words may not cost an answer that the keeper takes without them.
            let whole = serde_json::to_value(&body).expect("a message body is JSON");
            if body_bytes(&whole) > BODY_MAX {
                body.labels.clear();
            }
            Ok(body)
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

    fn order(&self, body: &[u8]) -> Result<Reply, Reply> {
        let request: OrderRequest = parse(body)?;
        check_order(&request.order).map_err(|reason| refuse(422, reason))?;
        let id = self.id("/next/api/order", &request.request_id)?;
        let write = Write {
            key: "",
            to: ORDER_TO,
            replaces: request.replaces,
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
    fn undo(&self, body: &[u8]) -> Result<Reply, Reply> {
        let request: UndoRequest = parse(body)?;
        let id = self.id("/next/api/undo", &request.request_id)?;
        let write = Write {
            key: "",
            to: ORDER_TO,
            replaces: request.replaces,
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

/// The answers in effect as the commands print them, oldest first, and the rows of the channel
/// that this program cannot read.
pub(super) fn answers(
    keeper: &Keeper,
    key: Option<&str>,
) -> Result<(Vec<Value>, Vec<Value>), Failure> {
    let chains = in_effect::<AnswerBody>(keeper, key, None)?;
    let mut rows: Vec<Row<AnswerBody>> = chains.rows.into_values().collect();
    rows.sort_by_key(|row| row.seq);
    let answers = rows
        .into_iter()
        .map(|row| {
            let body = row.body;
            json!({"seq": row.seq, "key": row.key, "options": body.options,
                "labels": body.labels, "text": body.text, "login": body.login, "at": body.at,
                "to": row.to, "delivery": row.delivery, "epoch": body.epoch,
                "question_sha256": body.question_sha256})
        })
        .collect();
    Ok((answers, chains.unreadable))
}

/// The number of the answer in effect instead of answer `seq`, when a newer one replaced it.
pub(super) fn replaced_by(keeper: &Keeper, seq: i64) -> Result<Option<i64>, Failure> {
    let mut key = None;
    let chains = follow::<AnswerBody>(keeper, None, None, |row| {
        if row.seq == seq {
            key = Some(row.key.clone());
        }
    })?;
    let now = key.map(|key| chains.head(&key));
    Ok(now.filter(|now| *now != seq))
}

/// Whether the item differs from the one an answer of `answers` was given for.
pub(super) fn item_changed(keeper: &Keeper, answer: &Value) -> Result<bool, Failure> {
    let key = answer["key"].as_str().unwrap_or_default().to_owned();
    let query = [
        ("key".to_owned(), key),
        ("fmt".to_owned(), "json".to_owned()),
    ];
    let item = keeper.get("show", &query, None)?;
    Ok(item["epoch"] != answer["epoch"]
        || answer["question_sha256"] != stored_digest(&item).as_str())
}

/// The saved order in effect: an empty one with `seq` 0 when none was saved, a null one when it
/// cannot be read. `unreadable` lists the rows that cannot be read, when there are any.
pub(super) fn saved_order(keeper: &Keeper) -> Result<Value, Failure> {
    let mut chains = in_effect::<OrderBody>(keeper, None, None)?;
    let seq = chains.head("");
    let mut order = match chains.rows.remove("") {
        Some(row) => json!({"order": row.body.order, "login": row.body.login, "at": row.body.at,
            "seq": row.seq}),
        None => {
            let none = if seq == 0 { json!([]) } else { Value::Null };
            json!({"order": none, "login": null, "at": null, "seq": seq})
        }
    };
    if !chains.unreadable.is_empty() {
        order["unreadable"] = json!(chains.unreadable);
    }
    Ok(order)
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Run one admitted request to its end, before `deadline`.
pub(super) fn handle(
    config: &Config,
    keeper: &Keeper,
    deadline: Instant,
    login: &str,
    action: Action,
    body: &[u8],
) -> Reply {
    let session = Session {
        config,
        keeper,
        deadline,
        login,
    };
    match action {
        Action::State => session.state(),
        Action::Answer => session.answer(body),
        Action::Order => session.order(body),
        Action::Undo => session.undo(body),
    }
    .unwrap_or_else(|refusal| refusal)
}
