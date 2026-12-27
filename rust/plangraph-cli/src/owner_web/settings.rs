//! A wish for a settings edit is one event in the owner's existing write path.
mod policy;
pub(crate) mod publication;

use super::requests::{now, parse, shown_to_nobody, Session, Write, REPLY_RESERVE};
use super::store::{in_effect, note_unreadable, refuse, Body, Reply, Row, ORDER_TO};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub(super) const ROUTE: &str = "/next/api/setting";

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Wish {
    v: u8,
    kind: String,
    login: String,
    at: String,
    source: String,
    value: Option<u64>,
    before: u64,
    replaces: i64,
}

impl Body for Wish {
    const TRACE: &'static str = "owner-setting";
    const KIND: &'static str = "setting";
    const KEYED: bool = true;

    fn header(&self) -> (u8, &str, &str) {
        (self.v, &self.kind, &self.source)
    }

    fn replaces(&self) -> i64 {
        self.replaces
    }

    fn value(&self) -> Value {
        json!(self.value)
    }

    fn saved_by(&self) -> (&str, &str) {
        (&self.login, &self.at)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditRequest {
    request_id: String,
    key: String,
    value: Value,
    before: Option<u64>,
    replaces: i64,
}

/// Serialize the catalogue included in the owner's state reply.
pub fn editable_settings() -> Value {
    json!(policy::editable())
}

impl Session<'_> {
    /// Record one validated wish, or take the current one back.
    pub(super) fn save_setting(&self, body: &[u8]) -> Result<Reply, Reply> {
        let request: EditRequest = parse(body)?;
        let id = self.id(ROUTE, &request.request_id)?;
        let value = match request.value {
            Value::Null => None,
            value => Some(
                value
                    .as_u64()
                    .ok_or_else(|| refuse(422, "use a whole integer"))?,
            ),
        };
        let same = |row: &Row<Wish>| {
            Ok(row.key == request.key
                && row.body.value == value
                && value.is_none_or(|_| Some(row.body.before) == request.before)
                && row.body.replaces == request.replaces)
        };
        if let Some(reply) = self.repeat(&id, &same).map_err(shown_to_nobody)? {
            return Ok(shown_to_nobody(reply));
        }
        let target = policy::target(&request.key).map_err(|reason| refuse(422, &reason))?;
        let write = Write {
            key: &request.key,
            to: ORDER_TO,
            replaces: request.replaces,
            lift: None,
        };
        self.write(&id, write, same, |previous| {
            let before = match value {
                Some(value) => {
                    target
                        .validate(value)
                        .map_err(|reason| refuse(422, &reason))?;
                    let before = request
                        .before
                        .ok_or_else(|| refuse(422, "the source value is unknown"))?;
                    if value == before {
                        return Err(refuse(422, "the source already has that value"));
                    }
                    before
                }
                None => previous
                    .filter(|row| row.body.value.is_some())
                    .map(|row| row.body.before)
                    .ok_or_else(|| refuse(422, "there is no edit to undo"))?,
            };
            Ok(Wish {
                v: 1,
                kind: Wish::KIND.into(),
                login: self.login.into(),
                at: now(),
                source: "web".into(),
                value,
                before,
                replaces: request.replaces,
            })
        })
        .map(shown_to_nobody)
        .map_err(shown_to_nobody)
    }

    /// Add only the owner's catalogue and current wishes to the signed-in state.
    pub(super) fn settings_state(&self, state: &mut Value) {
        state["editable_settings"] = editable_settings();
        let deadline = self.deadline.checked_sub(REPLY_RESERVE);
        let Some(Ok(chains)) =
            deadline.map(|last| in_effect::<Wish>(self.keeper, None, Some(last)))
        else {
            state["settings_unreadable"] = json!(true);
            return;
        };
        note_unreadable(&chains.unreadable);
        let mut settings: Map<String, Value> = chains
            .rows
            .into_iter()
            .map(|(key, row)| {
                let Wish {
                    value, login, at, ..
                } = row.body;
                (
                    key,
                    json!({"value": value, "seq": row.seq, "login": login, "at": at}),
                )
            })
            .collect();
        settings.extend(
            chains
                .hidden
                .into_iter()
                .map(|(key, seq)| (key, json!({"seq": seq, "unreadable": true}))),
        );
        state["settings"] = settings.into();
    }
}
