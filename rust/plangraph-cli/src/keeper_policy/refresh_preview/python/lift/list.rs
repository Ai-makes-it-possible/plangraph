//! The list of a question. It is a row of the append-only `messages` table to the recipient
//! `bus-ack`, which `post_message` refuses to everybody, so only `lift-list` writes one. The
//! keeper connection refuses DDL, so there is no table of its own. The number of the row is the
//! revision of the list; the newest row of a question is the list, also an empty one.
use super::{item, resolve, select, shown, Object, Python, Result};
use crate::keeper_policy::refresh_preview::python::delivery::refused;
use crate::owner_web::stored_digest;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const TRACE: &str = "lift-list";
/// The recipient that no posted message may name.
pub(super) const RECIPIENT: &str = "bus-ack";
const MOST: usize = 200;

pub(super) struct List {
    revision: i64,
    pub option: String,
    pub keys: Vec<String>,
    /// The digest of the question as it was when the list was written.
    pub question_sha256: String,
}

impl List {
    /// SHA-256 of the revision, the option and the keys, joined by U+001F.
    pub fn sha256(&self) -> String {
        let revision = self.revision.to_string();
        let mut parts = vec![revision.as_str(), self.option.as_str()];
        parts.extend(self.keys.iter().map(String::as_str));
        format!("{:x}", Sha256::digest(parts.join("\u{1f}")))
    }
}

/// The newest list of every question, by the live key of the question.
pub(super) fn latest<'py>(py: &'py Python, store: &Object<'py>) -> Result<BTreeMap<String, List>> {
    let rows = select(
        py,
        store,
        "SELECT seq, key, body FROM messages WHERE trace_id = ? AND \"to\" = ? ORDER BY seq",
        json!([TRACE, RECIPIENT]),
        &["seq", "key", "body"],
    )?;
    let mut lists = BTreeMap::new();
    for row in rows {
        let body: Value = row[2]
            .as_str()
            .and_then(|body| serde_json::from_str(body).ok())
            .unwrap_or_default();
        let (Some(revision), Some(key)) = (row[0].as_i64(), row[1].as_str()) else {
            return Err("a lift list row has no number or key".into());
        };
        // A row that cannot be read hides the list before it and lifts nothing.
        let readable = body["v"] == 1;
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let keys = body["keys"].as_array().filter(|_| readable);
        let list = List {
            revision,
            option: text(&body["option"]),
            keys: keys.into_iter().flatten().map(text).collect(),
            question_sha256: text(&body["question_sha256"]),
        };
        lists.insert(resolve(py, store, key)?, list);
    }
    Ok(lists)
}

/// Write the list of a question, inside the caller's transaction. An empty one removes it.
pub(super) fn write<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    question: &str,
    option: Option<&str>,
    keys: &[String],
) -> Result<Option<Value>> {
    let refuse = |code: &str, reason: &str| refused(py, code, reason).map(|_| None);
    let question = resolve(py, store, question)?;
    if item(py, store, &question)?.is_null() {
        return refuse("unknown_key", &format!("no item {question}"));
    }
    let asked = shown(py, store, &question)?;
    if keys.len() > MOST {
        return refuse("validation", "a list holds at most 200 keys");
    }
    let option = if keys.is_empty() {
        ""
    } else {
        let offered = asked["choices"]["options"].as_array();
        let Some(option) = option.filter(|id| {
            offered
                .into_iter()
                .flatten()
                .any(|offered| offered["id"] == *id)
        }) else {
            return refuse("validation", "the question has no such option");
        };
        option
    };
    let mut live = Vec::new();
    for key in keys {
        let key = resolve(py, store, key)?;
        if item(py, store, &key)?.is_null() {
            return refuse("unknown_key", &format!("no item {key}"));
        }
        if live.contains(&key) {
            return refuse("validation", &format!("{key} is listed twice"));
        }
        live.push(key);
    }
    let body = json!({"v": 1, "option": option, "keys": live,
        "question_sha256": stored_digest(&asked)});
    let Some(revision) = append(py, store, principal, TRACE, &question, &body)? else {
        return Ok(None);
    };
    let list = List {
        revision,
        option: option.into(),
        keys: live,
        question_sha256: String::new(),
    };
    Ok(Some(
        json!({"key": question, "option": list.option, "keys": list.keys,
        "revision": list.revision, "sha256": list.sha256()}),
    ))
}

/// Append a row that `post_message` refuses to everybody, and give back its number.
pub(super) fn append<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    trace: &str,
    key: &str,
    body: &Value,
) -> Result<Option<i64>> {
    let now: f64 = store.raising("now", &[])?.decode_json()?;
    let name = principal.attr("name")?;
    let row = store
        .attr("_insert_message")?
        .call_with_keywords_preserving(
            &[],
            &[
                ("from", &name),
                ("to", &py.text(RECIPIENT)?),
                ("trace_id", &py.text(trace)?),
                ("key", &py.text(key)?),
                ("run_id", &py.text("")?),
                ("attempt_n", &py.int(0)?),
                ("ts", &py.json(&json!((now * 1000.0) as i64))?),
                ("ack_state", &py.text("delivered")?),
                ("posted_by", &name),
                ("body", &py.json(body)?),
            ],
        )?;
    let Some(row) = row else {
        return Ok(None);
    };
    let seq = row.method("__getitem__", &[&py.text("seq")?])?;
    seq.decode_json().map(Some)
}

/// Post the answer `message` while the list of `key` with the hash `shown` is in effect, inside
/// the caller's transaction.
pub(super) fn answer<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    message: &Value,
    key: &str,
    shown: &str,
) -> Result<Option<Value>> {
    let current = latest(py, store)?.remove(&resolve(py, store, key)?);
    if !current.is_some_and(|list| !list.keys.is_empty() && list.sha256() == shown) {
        return refused(py, "list_changed", "the shown list is not in effect").map(|_| None);
    }
    // While `_batch` is set, the write block of `post_message` joins this transaction.
    let batch = store.attr("_batch")?;
    store.set("_batch", &py.dict()?)?;
    let none = py.module("builtins")?.attr("None")?;
    let row = store
        .attr("post_message")?
        .call_preserving_error(&[principal, &none, &py.json(message)?], || {
            store.set("_batch", &batch)
        })?;
    match row {
        Some(row) => Ok(Some(json!({ "row": row.decode_json::<Value>()? }))),
        None => Ok(None),
    }
}

/// The lists with their keys and titles, all or one question's. Every key is resolved before
/// the read limit of the caller is asked, and one key outside it refuses the whole read
/// without naming anything.
pub(super) fn read<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    question: Option<&str>,
) -> Result<Option<Object<'py>>> {
    let mut lists = latest(py, store)?;
    let mut keys = BTreeSet::new();
    if let Some(question) = question {
        let question = resolve(py, store, question)?;
        lists.retain(|key, _| *key == question);
        keys.insert(question);
    }
    lists.retain(|_, list| !list.keys.is_empty());
    for (question, list) in &mut lists {
        for key in &mut list.keys {
            // The stored name stays in the hash; the live one is checked and shown.
            keys.insert(resolve(py, store, key)?);
        }
        keys.insert(question.clone());
    }
    let policy = py.module("plangraph.keeper.worker_policy")?;
    let check = policy.attr("check_project")?;
    let refusal = py.module("plangraph.keeper.errors")?.attr("Refused")?;
    for key in &keys {
        let key = py.text(key)?;
        if check
            .call_preserving_error(&[store, principal, &key], || Ok(()))?
            .is_none()
        {
            // Only a refusal is rewritten; a lost connection keeps its own class.
            if py.clear_if(&refusal) {
                return refused(py, "key_not_readable", "a key of the list may not be read");
            }
            return Ok(None);
        }
    }
    let mut reply = Vec::new();
    for (question, list) in lists {
        let mut items = Vec::new();
        for key in &list.keys {
            let key = resolve(py, store, key)?;
            let found = item(py, store, &key)?;
            if found.is_null() {
                return refused(py, "unknown_key", "a key of the list names no item");
            }
            items.push(json!({"key": key, "title": found["title"]}));
        }
        reply.push(
            json!({"key": question, "option": list.option, "sha256": list.sha256(),
            "items": items}),
        );
    }
    py.json(&json!({ "lists": reply })).map(Some)
}
