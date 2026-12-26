//! The store is the keeper table `messages`. Here: what a saved row is, which row is in
//! effect, what an item takes and what the commands read. `handle` runs one admitted request
//! of the page, whose work is in `requests`. The doors in `serve` come first.
use super::requests::{Memory, Session};
use super::rights::Who;
use super::Config;
use crate::fleet_msg::endpoint::Keeper;
use crate::fleet_msg::Failure;
use crate::keeper_policy::decision_parts;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::time::Instant;

mod rows;
pub(crate) use rows::answer_head;
pub(super) use rows::{
    counting, follow, in_effect, note_unreadable, remaining, unreadable_line, AnswerBody, Body,
    Chains, LaterBody, MoreBody, OrderBody, Row,
};

/// The only principal whose rows count; it names itself as the sender.
pub(crate) const SENDER: &str = "owner-web";
/// The trace of the rows that hold answers.
pub(crate) const ANSWER_TRACE: &str = "owner-answer";
/// The order's addressee, a name without a session.
pub(super) const ORDER_TO: &str = "owner-log";
const TEXT_MAX: usize = 2000;
pub(super) const BODY_MAX: usize = 4096;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Action {
    State,
    Answer,
    Order,
    Undo,
    Later,
    More,
    Profile,
    Setting,
    History,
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
pub(super) fn check_length<B: Body>(body: &B, sent: &Value) -> Result<(), Reply> {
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
/// stores none, so a line of the block `Decision parts:` says it.
fn several_answers(item: &Value) -> bool {
    let field = &item["choices"]["multiple"];
    if !field.is_null() {
        return field == true;
    }
    let description = item["description"].as_str().unwrap_or_default();
    decision_parts::only(&decision_parts::lines(description), "Several answers:") == Some("yes")
}

/// The form of an item key or of an old name of an item.
pub(super) fn is_item_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// E5: whether an item takes an answer at all.
pub(super) fn check_open(item: &Value) -> Result<(), &'static str> {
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
pub(super) fn words(item: &Value, options: &[String]) -> Vec<String> {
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
pub(super) fn check_choice(
    item: &Value,
    options: &[String],
    text: &str,
) -> Result<(), &'static str> {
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
pub(crate) fn stored_digest(item: &Value) -> String {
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

/// The rows in effect of one kind as the commands print them, oldest first, the rows of the
/// channel that this program cannot read and, when a newer row replaced the one asked for, the
/// number in effect instead of it.
type Read = (Vec<Value>, Vec<Value>, Option<i64>);

/// All three from one reading of the rows.
fn listed<B: Body>(
    keeper: &Keeper,
    key: Option<&str>,
    take: Option<i64>,
    deadline: Option<Instant>,
    entry: impl Fn(Row<B>) -> Value,
) -> Result<Read, Failure> {
    let mut taken = None;
    let chains = follow::<B>(keeper, key, deadline, |row| {
        if Some(row.seq) == take {
            taken = Some(row.key.clone());
        }
    })?;
    let newer = taken
        .map(|key| chains.head(&key))
        .filter(|now| Some(*now) != take);
    let mut rows: Vec<Row<B>> = chains.rows.into_values().collect();
    rows.sort_by_key(|row| row.seq);
    let entries = rows.into_iter().map(entry).collect();
    Ok((entries, chains.unreadable, newer))
}

pub(super) fn answers(
    keeper: &Keeper,
    key: Option<&str>,
    take: Option<i64>,
    deadline: Option<Instant>,
) -> Result<Read, Failure> {
    listed::<AnswerBody>(keeper, key, take, deadline, |row| {
        let body = row.body;
        json!({"seq": row.seq, "key": row.key, "options": body.options,
            "labels": body.labels, "text": body.text, "login": body.login, "at": body.at,
            "to": row.to, "delivery": row.delivery, "epoch": body.epoch,
            "question_sha256": body.question_sha256})
    })
}

/// The requests for more information in effect.
pub(super) fn requests(
    keeper: &Keeper,
    key: Option<&str>,
    take: Option<i64>,
    deadline: Option<Instant>,
) -> Result<Read, Failure> {
    listed::<MoreBody>(keeper, key, take, deadline, |row| {
        let body = row.body;
        json!({"seq": row.seq, "key": row.key, "text": body.words, "login": body.login,
            "at": body.at, "to": row.to, "delivery": row.delivery,
            "question_sha256": body.question_sha256, "withdrawn": body.words.is_empty()})
    })
}

/// Whether the text of the item differs from the one a request was made about.
pub(super) fn text_changed(keeper: &Keeper, request: &Value) -> Result<bool, Failure> {
    let item = shown_item(keeper, request)?;
    Ok(request["question_sha256"] != stored_digest(&item).as_str())
}

/// The item of a printed row.
fn shown_item(keeper: &Keeper, row: &Value) -> Result<Value, Failure> {
    let key = row["key"].as_str().unwrap_or_default().to_owned();
    let query = [
        ("key".to_owned(), key),
        ("fmt".to_owned(), "json".to_owned()),
    ];
    keeper.get("show", &query, None)
}

/// Whether the item differs from the one an answer of `answers` was given for.
pub(super) fn item_changed(keeper: &Keeper, answer: &Value) -> Result<bool, Failure> {
    let item = shown_item(keeper, answer)?;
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

/// Run one admitted request to its end, before `deadline`.
pub(super) fn handle(
    config: &Config,
    keeper: &Keeper,
    memory: &Memory,
    deadline: Instant,
    (who, login): (&Who, &str),
    action: Action,
    body: &[u8],
) -> Reply {
    let session = Session {
        config,
        keeper,
        memory,
        deadline,
        login,
    };
    match (who, action) {
        (Who::Owner, Action::Answer) => session.answer(body),
        (Who::Owner, Action::Order) => session.order(body),
        (Who::Owner, Action::Undo) => session.undo(body),
        (Who::Owner, Action::Later) => session.later(body),
        (Who::Owner, Action::More) => session.more(body),
        (Who::Owner, Action::Setting) => session.save_setting(body),
        // It refuses another login itself.
        (_, Action::History) => session.history(),
        (Who::Owner, Action::Profile) => session.save_profile(&[], body),
        (Who::Reader(projects), Action::Profile) => session.save_profile(projects, body),
        (Who::Owner, Action::State) => session
            .state(who)
            .map(|reply| session.settings_state(reply)),
        (_, Action::State) => session.state(who),
        _ => Err(refuse(403, "the login may not do this")),
    }
    .unwrap_or_else(|refusal| refusal)
}
