//! Keeper row decoding and replacement chains.
use super::{ANSWER_TRACE, SENDER};
use crate::fleet_msg::endpoint::Keeper;
use crate::fleet_msg::{rows, Failure};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Rows of one Keeper messages response.
const PAGE: usize = 1000;

/// A message body of version 1. A body with any other set of fields is not read.
pub(in crate::owner_web) trait Body:
    Serialize + DeserializeOwned + PartialEq
{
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
pub(in crate::owner_web) struct AnswerBody {
    pub(in crate::owner_web) v: u8,
    pub(in crate::owner_web) kind: String,
    pub(in crate::owner_web) login: String,
    pub(in crate::owner_web) at: String,
    pub(in crate::owner_web) source: String,
    pub(in crate::owner_web) options: Vec<String>,
    /// The words of `options` as the item had them; absent with none chosen and in older rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(in crate::owner_web) labels: Vec<String>,
    pub(in crate::owner_web) text: String,
    pub(in crate::owner_web) replaces: i64,
    pub(in crate::owner_web) epoch: i64,
    pub(in crate::owner_web) question_sha256: String,
    /// The hash of the lift list the page showed; a program that does not know it reads no
    /// such row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::owner_web) lift_sha256: Option<String>,
}

impl Body for AnswerBody {
    const TRACE: &'static str = ANSWER_TRACE;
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
pub(in crate::owner_web) struct OrderBody {
    pub(in crate::owner_web) v: u8,
    pub(in crate::owner_web) kind: String,
    pub(in crate::owner_web) login: String,
    pub(in crate::owner_web) at: String,
    pub(in crate::owner_web) source: String,
    pub(in crate::owner_web) order: Vec<String>,
    pub(in crate::owner_web) replaces: i64,
    pub(in crate::owner_web) previous: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::owner_web) undo_of: Option<i64>,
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

/// "Remind me on <day>"; no answer. An empty day takes the reminder back.
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(in crate::owner_web) struct LaterBody {
    pub(in crate::owner_web) v: u8,
    pub(in crate::owner_web) kind: String,
    pub(in crate::owner_web) login: String,
    pub(in crate::owner_web) at: String,
    pub(in crate::owner_web) source: String,
    pub(in crate::owner_web) day: String,
    pub(in crate::owner_web) replaces: i64,
}

impl Body for LaterBody {
    const TRACE: &'static str = "owner-later";
    const KIND: &'static str = "later";
    const KEYED: bool = true;
    fn header(&self) -> (u8, &str, &str) {
        (self.v, &self.kind, &self.source)
    }
    fn replaces(&self) -> i64 {
        self.replaces
    }
    fn value(&self) -> Value {
        json!({"day": self.day})
    }
    fn saved_by(&self) -> (&str, &str) {
        (&self.login, &self.at)
    }
}

/// "I need more information"; no answer.
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(in crate::owner_web) struct MoreBody {
    pub(in crate::owner_web) v: u8,
    pub(in crate::owner_web) kind: String,
    pub(in crate::owner_web) login: String,
    pub(in crate::owner_web) at: String,
    pub(in crate::owner_web) source: String,
    /// Not `text`: what types the `text` of any row into a session leaves these alone. Empty
    /// takes the request back.
    pub(in crate::owner_web) words: String,
    pub(in crate::owner_web) replaces: i64,
    pub(in crate::owner_web) epoch: i64,
    pub(in crate::owner_web) question_sha256: String,
}

impl Body for MoreBody {
    const TRACE: &'static str = "owner-more";
    const KIND: &'static str = "more";
    const KEYED: bool = true;
    fn header(&self) -> (u8, &str, &str) {
        (self.v, &self.kind, &self.source)
    }
    fn replaces(&self) -> i64 {
        self.replaces
    }
    fn value(&self) -> Value {
        json!({"text": self.words})
    }
    fn saved_by(&self) -> (&str, &str) {
        (&self.login, &self.at)
    }
    fn text(&self) -> &str {
        &self.words
    }
}

#[derive(Clone)]
pub(in crate::owner_web) struct Row<B> {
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
pub(in crate::owner_web) fn counting<B: Body>(row: &Value) -> Option<Row<B>> {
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
pub(in crate::owner_web) fn remaining(
    deadline: Option<Instant>,
) -> Result<Option<Duration>, Failure> {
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
pub(in crate::owner_web) struct Chains<B> {
    /// The row in effect by key.
    pub rows: BTreeMap<String, Row<B>>,
    /// The keys whose row in effect this program cannot read, with its number.
    pub hidden: BTreeMap<String, i64>,
    /// Every row of the channel that this program cannot read, as `{seq, key}`.
    pub unreadable: Vec<Value>,
}

impl<B: Body> Chains<B> {
    fn new() -> Self {
        Self {
            rows: BTreeMap::new(),
            hidden: BTreeMap::new(),
            unreadable: Vec::new(),
        }
    }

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

    /// One row of `messages`, oldest first: the whole rule of which row is in effect.
    fn step(&mut self, value: &Value, seq: i64, took: &mut impl FnMut(&Row<B>)) {
        match counting::<B>(value) {
            Some(row) => self.take(row, took),
            None if of_owner::<B>(value) => self.cannot_read(value, seq),
            None => {}
        }
    }

    /// A row that cannot be read may have replaced the row in effect, unless it names another.
    fn cannot_read(&mut self, row: &Value, seq: i64) {
        let key = row["key"].as_str().unwrap_or_default();
        self.unreadable.push(json!({"seq": seq, "key": key}));
        let chain = if B::KEYED { key } else { "" };
        let replaced = row["body"]["replaces"].as_i64();
        if (B::KEYED && key.is_empty()) || replaced.is_some_and(|old| old != self.head(chain)) {
            return;
        }
        self.rows.remove(chain);
        self.hidden.insert(chain.into(), seq);
    }
}

pub(in crate::owner_web) fn in_effect<B: Body>(
    keeper: &Keeper,
    key: Option<&str>,
    deadline: Option<Instant>,
) -> Result<Chains<B>, Failure> {
    follow(keeper, key, deadline, |_| {})
}

/// `in_effect`, telling `took` each row that takes effect, oldest first.
pub(in crate::owner_web) fn follow<B: Body>(
    keeper: &Keeper,
    key: Option<&str>,
    deadline: Option<Instant>,
    mut took: impl FnMut(&Row<B>),
) -> Result<Chains<B>, Failure> {
    let mut chains = Chains::new();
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
            chains.step(value, since, &mut took);
        }
        if page.len() < PAGE {
            return Ok(chains);
        }
    }
}

/// The number of the answer in effect among the rows of one item key, oldest first; none
/// without one, and none when the row in effect cannot be read.
pub(crate) fn answer_head(rows: &[Value]) -> Option<i64> {
    let mut chains = Chains::<AnswerBody>::new();
    for row in rows {
        chains.step(row, row["seq"].as_i64()?, &mut |_| {});
    }
    chains.rows.into_values().next().map(|row| row.seq)
}

/// What a reader says of a row that it cannot read.
pub(in crate::owner_web) fn unreadable_line(row: &Value) -> String {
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
pub(in crate::owner_web) fn note_unreadable(rows: &[Value]) {
    for row in rows {
        eprintln!("owner-web: {}", unreadable_line(row));
    }
}
