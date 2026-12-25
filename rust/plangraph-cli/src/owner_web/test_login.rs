//! The test login: it saves answers for one item, to prove the way of a save in production, and
//! never speaks for the owner. Its rows stand in a channel of their own that no receiver reads.
use super::requests::{check_digest, now, parse, shown_to_nobody, AnswerRequest, Session, Write};
use super::store::{
    body_bytes, follow, in_effect, note_unreadable, refuse, stored_digest, words, Body, Reply, Row,
    BODY_MAX, ORDER_TO,
};
use super::{all_read, printable};
use crate::fleet_msg::endpoint::Keeper;
use crate::fleet_msg::Failure;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// As an answer, but of another trace and with `words`, not `text`: nothing that reads answers,
/// or types the `text` of a row into a session, takes it.
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct TestBody {
    v: u8,
    kind: String,
    login: String,
    at: String,
    source: String,
    options: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    labels: Vec<String>,
    words: String,
    replaces: i64,
    epoch: i64,
    question_sha256: String,
}

impl Body for TestBody {
    const TRACE: &'static str = "owner-test";
    const KIND: &'static str = "test";
    const KEYED: bool = true;
    /// Another login that is set for the same item starts its own chain and sees none of this one.
    fn chain(key: &str, login: &str) -> String {
        format!("{key}\n{login}")
    }
    fn header(&self) -> (u8, &str, &str) {
        (self.v, &self.kind, &self.source)
    }
    fn replaces(&self) -> i64 {
        self.replaces
    }
    fn value(&self) -> Value {
        json!({"options": self.options, "labels": self.labels, "text": self.words})
    }
    fn saved_by(&self) -> (&str, &str) {
        (&self.login, &self.at)
    }
    fn text(&self) -> &str {
        &self.words
    }
    fn asked(&self) -> Option<(i64, String)> {
        Some((self.epoch, self.question_sha256.clone()))
    }
}

const ONE_ITEM: &str = "this login saves for its test item only";

impl Session<'_> {
    /// Its own answer of the test item and nothing of the owner's rows.
    pub(super) fn test_state(&self, key: &str) -> Result<Reply, Reply> {
        let chains = in_effect::<TestBody>(self.keeper, Some(key), Some(self.deadline))?;
        note_unreadable(&chains.unreadable);
        let chain = TestBody::chain(key, self.login);
        let mut answers = Map::new();
        if let Some(row) = chains.rows.get(&chain) {
            let changed = self.items(self.deadline)?.get(key) != row.body.asked().as_ref();
            let mut answer = row.body.value();
            answer["login"] = json!(row.body.login);
            answer["at"] = json!(row.body.at);
            answer["seq"] = json!(row.seq);
            answer["to"] = Value::Null;
            answer["delivery"] = json!(row.delivery);
            answer["item_changed"] = json!(changed);
            answers.insert(key.into(), answer);
        }
        let order = json!({"order": [], "login": null, "at": null, "seq": 0});
        let mut state = json!({"can_write": true, "login": self.login, "answers": answers,
            "order": order, "can_undo": false, "test_key": key});
        if let Some(seq) = chains.hidden.get(&chain) {
            state["unreadable"] = json!([{"key": key, "seq": seq}]);
        }
        Ok(Reply(200, state))
    }

    /// Save for the test item, by the rules of an answer of the owner.
    pub(super) fn test_answer(&self, key: &str, body: &[u8]) -> Result<Reply, Reply> {
        let request: AnswerRequest = parse(body)?;
        let id = self.id("/next/api/answer#test", &request.request_id)?;
        check_digest(&request.shown)?;
        if request.key != key {
            return Err(refuse(422, ONE_ITEM));
        }
        // Before a repeat too. Moved, the name stands for another item than the one that is set.
        let (item, found, epoch) = self.named(key)?;
        if found != key {
            return Err(refuse(422, ONE_ITEM));
        }
        let same = |row: &Row<TestBody>| {
            Ok(row.key == key
                && row.body.login == self.login
                && request.lift_shown.is_none()
                && row.body.options == request.options
                && row.body.words == request.text
                && row.body.replaces == request.replaces)
        };
        if let Some(reply) = self.repeat(&id, &same).map_err(shown_to_nobody)? {
            return Ok(shown_to_nobody(reply));
        }
        let write = Write {
            key,
            to: ORDER_TO,
            replaces: request.replaces,
            lift: None,
        };
        let saved = self.write(&id, write, same, |_| {
            self.admitted(&item, &request)?;
            let mut body = TestBody {
                v: 1,
                kind: TestBody::KIND.into(),
                login: self.login.into(),
                at: now(),
                source: "web".into(),
                options: request.options.clone(),
                labels: words(&item, &request.options),
                words: request.text.clone(),
                replaces: request.replaces,
                epoch,
                question_sha256: stored_digest(&item),
            };
            let whole = serde_json::to_value(&body).expect("a message body is JSON");
            if body_bytes(&whole) > BODY_MAX {
                body.labels.clear();
            }
            Ok(body)
        });
        saved.map(shown_to_nobody).map_err(shown_to_nobody)
    }
}

/// The rows of the test login in effect, oldest first, and those that cannot be read.
fn rows(keeper: &Keeper, key: Option<&str>) -> Result<(Vec<Value>, Vec<Value>), Failure> {
    let chains = follow::<TestBody>(keeper, key, None, |_| {})?;
    let mut held: Vec<Row<TestBody>> = chains.rows.into_values().collect();
    held.sort_by_key(|row| row.seq);
    let entries = held.into_iter().map(|row| {
        let body = row.body;
        json!({"seq": row.seq, "key": row.key, "options": body.options, "labels": body.labels,
            "text": body.words, "login": body.login, "at": body.at})
    });
    Ok((entries.collect(), chains.unreadable))
}

/// `owner answers --test`: the rows of the test login, which nobody takes.
pub(super) fn print(
    keeper: &Keeper,
    key: Option<&str>,
    since: i64,
    json: bool,
) -> Result<(), Failure> {
    let (mut entries, unreadable) = rows(keeper, key)?;
    entries.retain(|row| row["seq"].as_i64().is_some_and(|seq| seq > since));
    if json {
        let mut listed = json!({ "answers": entries });
        if !unreadable.is_empty() {
            listed["unreadable"] = unreadable.clone().into();
        }
        println!("{listed}");
    } else {
        for row in &entries {
            println!(
                "#{} {} by {} at {} (a test, not an answer)",
                row["seq"],
                printable(&row["key"]),
                printable(&row["login"]),
                printable(&row["at"])
            );
            let options = row["options"].as_array().into_iter().flatten();
            let options: Vec<String> = options.map(printable).collect();
            println!("  options: {}", options.join(", "));
            println!("  text: {}", printable(&row["text"]));
        }
    }
    all_read(&unreadable)
}
