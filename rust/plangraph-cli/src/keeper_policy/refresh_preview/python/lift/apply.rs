//! `lift --answer SEQ`: every check and the whole effect in one Store transaction. Each refusal
//! names its cause as its code and changes nothing.
use super::{item, list, resolve, select, shown, Object, Python, Result};
use crate::keeper_policy::refresh_preview::python::delivery::refused;
use crate::owner_web::{answer_head, stored_digest, ANSWER_TRACE, SENDER};
use serde_json::{json, Value};

/// A row of `messages` in the shape that `GET messages` returns, as far as an answer needs it.
const ROW: &str = "SELECT seq, \"from\" AS sender, \"to\" AS recipient, body, trace_id, key, \
    posted_by FROM messages";
const COLUMNS: [&str; 7] = [
    "seq",
    "sender",
    "recipient",
    "body",
    "trace_id",
    "key",
    "posted_by",
];

fn message(row: &[Value]) -> Value {
    let body: Value = row[3]
        .as_str()
        .and_then(|body| serde_json::from_str(body).ok())
        .unwrap_or_default();
    json!({"seq": row[0], "from": row[1], "to": row[2], "body": body, "trace_id": row[4],
        "key": row[5], "posted_by": row[6], "delivery": "unconfirmed"})
}

/// Lift the items of the answer `seq`: the whole list of its question, or the `named` of it.
pub(super) fn lift<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    owner: &str,
    seq: i64,
    named: &[String],
) -> Result<Option<Value>> {
    let refuse = |code: &str, reason: &str| refused(py, code, reason).map(|_| None);
    let found = select(
        py,
        store,
        &format!("{ROW} WHERE seq = ?"),
        json!([seq]),
        &COLUMNS,
    )?;
    let Some(answer) = found.first().map(|row| message(row)).filter(|row| {
        row["posted_by"] == SENDER
            && row["from"] == SENDER
            && row["trace_id"] == ANSWER_TRACE
            && row["body"]["login"] == owner
    }) else {
        return refuse(
            "not_owner",
            &format!("message {seq} is no answer of the owner"),
        );
    };
    let question = answer["key"].as_str().unwrap_or_default();
    let rows: Vec<Value> = select(
        py,
        store,
        &format!("{ROW} WHERE trace_id = ? AND key = ? ORDER BY seq"),
        json!([ANSWER_TRACE, question]),
        &COLUMNS,
    )?
    .iter()
    .map(|row| message(row))
    .collect();
    if answer_head(&rows) != Some(seq) {
        return refuse(
            "replaced",
            &format!("message {seq} is not the answer in effect for {question}"),
        );
    }
    // The key is taken as it was answered: a question that moved since is cancelled under it.
    let asked = item(py, store, question)?;
    if asked.is_null() || asked["state"] == "cancelled" {
        return refuse("withdrawn", &format!("{question} is cancelled or moved"));
    }
    let list = list::latest(py, store)?.remove(&resolve(py, store, question)?);
    let Some(list) = list else {
        return refuse("no_list", &format!("{question} never had a list"));
    };
    if list.keys.is_empty() {
        return refuse("withdrawn", &format!("the list of {question} was removed"));
    }
    let body = &answer["body"];
    let now_asked = stored_digest(&shown(py, store, question)?);
    if body["epoch"] != asked["epoch"]
        || body["question_sha256"] != now_asked.as_str()
        || list.question_sha256 != now_asked
    {
        return refuse(
            "question_changed",
            &format!("{question} is not the question that was listed and answered"),
        );
    }
    if body["lift_sha256"] != list.sha256().as_str() {
        return refuse(
            "list_changed",
            "the answer was not given to the list as it is now",
        );
    }
    if body["options"] != json!([list.option]) {
        return refuse(
            "other_option",
            &format!("only the option {} alone lifts", list.option),
        );
    }
    if body["text"] != "" {
        return refuse(
            "has_text",
            "the answer holds free text, which is never read",
        );
    }
    let mut listed = Vec::new();
    for key in &list.keys {
        listed.push(resolve(py, store, key)?);
    }
    let mut chosen = Vec::new();
    for key in named {
        let key = resolve(py, store, key)?;
        if !listed.contains(&key) {
            return refuse("not_in_list", &format!("{key} is not in the list"));
        }
        chosen.push(key);
    }
    listed.retain(|key| chosen.is_empty() || chosen.contains(key));
    let mut items = Vec::new();
    for key in listed {
        let found = item(py, store, &key)?;
        if found.is_null() {
            return refuse("unknown_key", &format!("no item {key}"));
        }
        items.push((key, found));
    }
    take_marks(py, store, principal, seq, question, &items)
}

/// Clear the mark of each open item that still has it, with one `kind_set` event each.
fn take_marks<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    seq: i64,
    question: &str,
    items: &[(String, Value)],
) -> Result<Option<Value>> {
    let now = store.raising("now", &[])?;
    let updated: Value = store.raising("_iso", &[&now])?.decode_json()?;
    let (mut lifted, mut unchanged, mut closed) = (Vec::new(), Vec::new(), Vec::new());
    for (key, found) in items {
        if found["state"] == "done" || found["state"] == "cancelled" {
            closed.push(key);
            continue;
        }
        // A mark set again after this answer lifted it is a new one, which it does not take.
        let marked = found["operator"] == true || found["operator"] == 1;
        if !marked || lifted_by(py, store, key, seq)? {
            unchanged.push(key);
            continue;
        }
        let sql = py.text(
            "UPDATE items SET operator=0, updated_at=? WHERE key=? AND epoch=? AND state=?",
        )?;
        let values = py.json(&json!([updated, key, found["epoch"], found["state"]]))?;
        let cursor = store.attr("conn")?.raising("execute", &[&sql, &values])?;
        let key_object = py.text(key)?;
        let state = py.json(&found["state"])?;
        let epoch = py.json(&found["epoch"])?;
        store.raising("_race_guard", &[&cursor, &key_object, &state, &epoch])?;
        let payload = py.json(&json!({"kind": found["kind"], "was": found["kind"],
            "wait": found["wait"], "operator": false, "answer_seq": seq}))?;
        let kind = py.text("kind_set")?;
        store.raising("_append", &[principal, &key_object, &kind, &payload, &now])?;
        lifted.push(key);
    }
    Ok(Some(
        json!({"answer": seq, "question": question, "lifted": lifted,
        "unchanged": unchanged, "closed": closed}),
    ))
}

/// Whether the answer `seq` has already taken the mark of this item, under any of its names.
fn lifted_by<'py>(py: &'py Python, store: &Object<'py>, key: &str, seq: i64) -> Result<bool> {
    let mut names: Vec<String> = store
        .raising("alias_sources", &[&py.text(key)?])?
        .decode_json()?;
    names.push(key.into());
    for name in names {
        let events = select(
            py,
            store,
            "SELECT payload FROM events WHERE key = ? AND type = ?",
            json!([name, "kind_set"]),
            &["payload"],
        )?;
        let by_this = events.iter().any(|row| {
            row[0]
                .as_str()
                .and_then(|payload| serde_json::from_str::<Value>(payload).ok())
                .is_some_and(|payload| payload["answer_seq"] == seq)
        });
        if by_this {
            return Ok(true);
        }
    }
    Ok(false)
}
