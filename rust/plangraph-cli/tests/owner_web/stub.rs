//! A stub keeper on the loopback address.
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::Mutex;
use std::time::Duration;

pub const TOKEN: &str = "stub-token";

/// The choices of the question every stub keeper starts with.
pub fn two_choices() -> Value {
    json!({"options": [{"id": "a", "label": "A"}, {"id": "b", "label": "B"}]})
}

/// What the stub does with the next `post_message`.
#[derive(Clone, Copy)]
pub enum Fault {
    Refuse,
    /// The row is stored and the answer is lost.
    DropAfterStore,
    /// The answer is lost and the row arrives later, by `deliver_parked`.
    Park,
    /// The keeper says it stored the row and did not.
    Lose,
    /// The stored row has another body.
    Alter,
    /// Another request with this message id and another text stores its row first.
    Rival,
    /// The keeper takes the request and does not answer.
    Block,
    /// The keeper holds the append: it stores and answers it when `deliver_parked` runs.
    Hold,
}

#[derive(Default)]
pub struct Keeper {
    pub rows: Vec<Value>,
    /// The entries of the change log, oldest first.
    pub changes: Vec<Value>,
    pub items: BTreeMap<String, Value>,
    pub aliases: BTreeMap<String, String>,
    pub posts: usize,
    pub fault: Option<Fault>,
    /// `snapshot` and `show` are answered only after this long.
    pub snapshot_delay: Option<Duration>,
    pub show_delay: Option<Duration>,
    /// `changelog`, and the lookup of an acknowledgement, are answered only after this long.
    pub changelog_delay: Option<Duration>,
    pub ack_delay: Option<Duration>,
    /// `changelog` is answered only once this is false again.
    pub changelog_held: bool,
    /// `changelog` answers with an error.
    pub changelog_broken: bool,
    /// `changelog` leaves out its `head_seq`: the reading fails after its last entry.
    pub changelog_headless: bool,
    /// The `since` of each reading of the change log.
    pub changelog_reads: Vec<i64>,
    pub snapshots: usize,
    /// The reading of the saved order is answered only after this long.
    pub order_delay: Option<Duration>,
    /// The reading of a profile is answered only after this long, or with an error.
    pub profile_delay: Option<Duration>,
    pub profile_broken: bool,
    /// The settings wish chain returns an error.
    pub settings_broken: bool,
    /// The paths asked for, in order.
    pub asked: Vec<String>,
    /// The sequence number each acknowledgement named.
    pub acks: Vec<Value>,
    /// The lift lists of `lift_list`; `None` is a keeper that does not know the verb.
    pub lists: Option<Vec<Value>>,
    /// The lift lists are answered only after this long.
    pub lists_delay: Option<Duration>,
    /// `messages` ignores the message id it is asked for.
    pub blind: bool,
    /// The parked rows arrive right after the next lookup of a message id.
    pub deliver_after_lookup: bool,
    /// Runs once, right after the next `show` or `aliases` was answered.
    pub after_read: Option<fn(&mut Keeper)>,
    /// Runs once, right after the next `messages` was answered.
    pub after_rows: Option<fn(&mut Keeper)>,
    /// Runs once, right after the next `lift_list` was answered.
    pub after_lists: Option<fn(&mut Keeper)>,
    hold: bool,
    append_held: bool,
    parked: Vec<Value>,
}

impl Keeper {
    /// Append a row as the keeper would, with `posted_by` from the authenticated caller.
    pub fn add_row(&mut self, posted_by: &str, mut row: Value) -> i64 {
        let seq = self.rows.last().map_or(0, |r| r["seq"].as_i64().unwrap()) + 1;
        row["seq"] = json!(seq);
        row["posted_by"] = json!(posted_by);
        row["delivery"] = json!("unconfirmed");
        self.rows.push(row);
        seq
    }

    pub fn deliver_parked(&mut self) {
        for row in std::mem::take(&mut self.parked) {
            self.add_row("owner-web", row);
        }
    }

    /// The item of a key or of an old name.
    pub fn find<'a>(&'a self, mut key: &'a str) -> Option<&'a Value> {
        while let Some(new) = self.aliases.get(key) {
            key = new;
        }
        self.items.get(key)
    }

    pub fn item(&mut self, key: &str, kind: &str, choices: Value) {
        let item = json!({"key": key, "kind": kind, "state": "open", "waits_on_operator": true,
            "epoch": 1, "choices": choices});
        self.items.insert(key.into(), item);
    }

    /// Move an item to another key, as a rehome does.
    pub fn rename(&mut self, old: &str, new: &str) {
        let mut item = self.items.remove(old).unwrap();
        item["key"] = json!(new);
        self.items.insert(new.into(), item);
        self.aliases.insert(old.into(), new.into());
    }

    fn read_done(&mut self) {
        if let Some(then) = self.after_read.take() {
            then(self);
        }
    }

    fn post(&mut self, fields: Value) -> Option<(u16, Value)> {
        self.posts += 1;
        if matches!(self.fault, Some(Fault::Rival)) {
            self.fault = None;
            let mut rival = fields.clone();
            rival["body"]["text"] = json!("the other request");
            self.add_row("owner-web", rival);
        }
        let existing = self.rows.iter().find(|r| r["msg_id"] == fields["msg_id"]);
        if let Some(row) = existing {
            return Some(if row["body"] == fields["body"] {
                (200, json!({ "row": row }))
            } else {
                (409, json!({"error": "conflict", "msg": "msg_id reused"}))
            });
        }
        let mut stored = fields;
        match self.fault.take() {
            Some(Fault::Refuse) => return Some((403, json!({"error": "forbidden", "msg": "no"}))),
            Some(Fault::Lose) => return Some((200, json!({"row": {}}))),
            Some(Fault::Park) => {
                self.parked.push(stored);
                return None;
            }
            Some(Fault::DropAfterStore) => {
                self.add_row("owner-web", stored);
                return None;
            }
            Some(Fault::Alter) => stored["body"]["at"] = json!("2000-01-01T00:00:00Z"),
            Some(Fault::Block) => {
                self.hold = true;
                return None;
            }
            Some(Fault::Hold) => {
                self.parked.push(stored);
                self.append_held = true;
                return Some((200, json!({"row": {}})));
            }
            Some(Fault::Rival) | None => {}
        }
        self.add_row("owner-web", stored);
        Some((200, json!({"row": self.rows.last()})))
    }

    fn reply(
        &mut self,
        path: &str,
        query: &BTreeMap<String, String>,
        body: Value,
    ) -> Option<(u16, Value)> {
        let found = |value: Value| Some((200, value));
        self.asked.push(path.to_owned());
        match path {
            "/v1/post_message" => self.post(body),
            "/v1/messages"
                if self.profile_broken
                    && query.get("trace_id").is_some_and(|t| t == "owner-profile") =>
            {
                Some((500, json!({"error": "internal", "msg": "broken"})))
            }
            "/v1/messages"
                if self.settings_broken
                    && query.get("trace_id").is_some_and(|t| t == "owner-setting") =>
            {
                Some((500, json!({"error": "internal", "msg": "broken"})))
            }
            "/v1/messages" => {
                let since: i64 = query.get("since").map_or(0, |v| v.parse().unwrap());
                let rows: Vec<&Value> = self
                    .rows
                    .iter()
                    .filter(|r| r["seq"].as_i64().unwrap() > since)
                    .filter(|r| {
                        ["trace_id", "key", "msg_id"]
                            .iter()
                            .filter(|f| !(self.blind && **f == "msg_id"))
                            .all(|f| query.get(*f).is_none_or(|v| r[*f] == v.as_str()))
                    })
                    .take(1000)
                    .collect();
                let reply = found(json!({ "rows": rows }));
                if query.contains_key("msg_id") && std::mem::take(&mut self.deliver_after_lookup) {
                    self.deliver_parked();
                }
                if let Some(then) = self.after_rows.take() {
                    then(self);
                }
                reply
            }
            "/v1/show" => {
                let reply = match self.find(&query["key"]) {
                    Some(item) => found(item.clone()),
                    None => Some((404, json!({"error": "not_found", "msg": "no item"}))),
                };
                self.read_done();
                reply
            }
            "/v1/aliases" => {
                let list = self
                    .aliases
                    .iter()
                    .map(|(old, new)| json!({"old": old, "new": new}));
                let reply = found(list.collect());
                self.read_done();
                reply
            }
            "/v1/ack_message" => {
                self.acks.push(body["seq"].clone());
                found(json!({}))
            }
            "/v1/changelog" if self.changelog_broken => {
                Some((500, json!({"error": "internal", "msg": "broken"})))
            }
            "/v1/changelog" => {
                let since: i64 = query["since"].parse().unwrap();
                self.changelog_reads.push(since);
                let seq = |entry: &&Value| entry["seq"].as_i64().unwrap();
                let new: Vec<&Value> = self.changes.iter().filter(|e| seq(e) > since).collect();
                let head = self.changes.iter().map(|e| seq(&e)).max().unwrap_or(0);
                let head = (!self.changelog_headless).then_some(head);
                found(json!({"since": query["since"], "head_seq": head, "entries": new}))
            }
            "/v1/lift_list" => {
                let reply = match &self.lists {
                    Some(lists) => {
                        let asked =
                            |list: &&Value| query.get("key").is_none_or(|key| list["key"] == *key);
                        let lists: Vec<&Value> = lists.iter().filter(asked).collect();
                        found(json!({ "lists": lists }))
                    }
                    None => Some((
                        404,
                        json!({"error": "not_found", "msg": "no route GET /lift_list"}),
                    )),
                };
                if let Some(then) = self.after_lists.take() {
                    then(self);
                }
                reply
            }
            "/v1/lift-answer" => {
                let message = body["message"].clone();
                let in_effect = |list: &Value| {
                    list["key"] == message["key"]
                        && list["sha256"] == message["body"]["lift_sha256"]
                };
                match &self.lists {
                    None => Some((
                        404,
                        json!({"error": "not_found", "msg": "no route POST /lift-answer"}),
                    )),
                    Some(lists) if !lists.iter().any(in_effect) => Some((
                        400,
                        json!({"error": "list_changed", "msg": "not in effect"}),
                    )),
                    Some(_) => self.post(message),
                }
            }
            "/v1/snapshot" => {
                self.snapshots += 1;
                found(json!({"items": self.items.values().collect::<Vec<_>>(), "aliases": {}}))
            }
            _ => Some((404, json!({"error": "not_found", "msg": "unknown path"}))),
        }
    }
}

fn decode(text: &str) -> String {
    let mut bytes = text.bytes();
    let mut out = Vec::new();
    while let Some(byte) = bytes.next() {
        match byte {
            b'%' => {
                let hex = [bytes.next().unwrap(), bytes.next().unwrap()];
                out.push(u8::from_str_radix(std::str::from_utf8(&hex).unwrap(), 16).unwrap());
            }
            b'+' => out.push(b' '),
            _ => out.push(byte),
        }
    }
    String::from_utf8(out).unwrap()
}

pub fn answer_keeper(stream: TcpStream, keeper: &Mutex<Keeper>) {
    let mut reader = BufReader::new(stream);
    let (mut line, mut length, mut token) = (String::new(), 0, String::new());
    reader.read_line(&mut line).unwrap();
    let target = line.split(' ').nth(1).unwrap_or_default().to_owned();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let Some((name, value)) = header.trim_end().split_once(": ") else {
            break;
        };
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse().unwrap(),
            "authorization" => token = value.to_owned(),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    assert_eq!(token, format!("Bearer {TOKEN}"));
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let query = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (decode(k), decode(v)))
        .collect();
    let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let (reply, hold, held, delay) = {
        let mut keeper = keeper.lock().unwrap();
        let reply = keeper.reply(path, &query, body);
        let held = std::mem::take(&mut keeper.append_held);
        let delay = match path {
            "/v1/snapshot" => keeper.snapshot_delay,
            "/v1/show" => keeper.show_delay,
            "/v1/changelog" => keeper.changelog_delay,
            "/v1/lift_list" => keeper.lists_delay,
            "/v1/messages" if query.get("trace_id").is_some_and(|t| t.starts_with("ack:")) => {
                keeper.ack_delay
            }
            "/v1/messages" if query.get("trace_id").is_some_and(|t| t == "owner-order") => {
                keeper.order_delay
            }
            "/v1/messages" if query.get("trace_id").is_some_and(|t| t == "owner-profile") => {
                keeper.profile_delay
            }
            _ => None,
        };
        (reply, std::mem::take(&mut keeper.hold), held, delay)
    };
    if let Some(delay) = delay {
        std::thread::sleep(delay);
    }
    while path == "/v1/changelog" && keeper.lock().unwrap().changelog_held {
        std::thread::sleep(Duration::from_millis(10));
    }
    while held && !keeper.lock().unwrap().parked.is_empty() {
        std::thread::sleep(Duration::from_millis(10));
    }
    if hold {
        // Longer than any limit of the service; the connection stays open.
        std::thread::sleep(Duration::from_secs(40));
    }
    if let Some((status, value)) = reply {
        let text = value.to_string();
        let _ = write!(
            reader.get_mut(),
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        );
    }
}
