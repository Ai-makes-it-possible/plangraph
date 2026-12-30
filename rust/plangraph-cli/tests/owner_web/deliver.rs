//! A saved answer reaches the session that asked: one line in its pass folder, by a fake clock.
use super::support::{call, config_text, own_uid, Request, Web};
use chrono::{DateTime, TimeDelta, Utc};
use plangraph_cli::owner_web::{Config, Delivery};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const KEY: &str = "demo:ASK";
/// The words of an answer, which may stand in the Keeper only.
const WORDS: &str = "teal with a broad edge";

#[path = "deliver_recovery.rs"]
mod recovery;

struct Sent {
    web: Web,
    folder: PathBuf,
}

impl Sent {
    /// The asker `writer` has waited on this computer; the service has started.
    fn new() -> Self {
        let web = Web::new();
        let folder = web.dir.path().join("pass");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("writer.seen"), "0\n").unwrap();
        web.keeper().items.get_mut(KEY).unwrap()["owner"] = json!("writer-3");
        let sent = Self { web, folder };
        sent.tick(0);
        sent
    }

    /// Mark a destination that completed a pass wait.
    fn listen(&self, role: &str) {
        fs::write(self.folder.join(format!("{role}.seen")), "0\n").unwrap();
    }

    fn settings(&self) -> String {
        format!("pass_dir = \"{}\"\n", self.folder.display())
    }

    /// The settings of a service with these lines added.
    fn config(&self, settings: &str) -> Result<Config, String> {
        let dir = self.web.dir.path();
        let file = dir.join("delivery.toml");
        let text = config_text(dir, self.web.url(), &dir.join("unused.sock"), "[\"demo\"]");
        fs::write(&file, settings.to_owned() + &text).unwrap();
        Config::load(&file, dir)
    }

    /// A delivery as a service that has just started makes it.
    fn delivery(&self, settings: &str) -> Delivery {
        Delivery::new(&self.config(settings).unwrap()).unwrap()
    }

    /// One round, `minutes` after now.
    fn tick(&self, minutes: i64) -> DateTime<Utc> {
        let now = Utc::now() + TimeDelta::minutes(minutes);
        self.delivery(&self.settings()).tick(now);
        now
    }

    /// The asker of `KEY` waits for this answer.
    fn block(&self) {
        self.web.keeper().items.get_mut(KEY).unwrap()["unblocks"] = json!(["demo:NEXT"]);
    }

    fn save(&self, id: u64, key: &str, options: &[&str], replaces: i64) -> i64 {
        let (status, reply) = self.web.answer(id, key, options, WORDS, replaces);
        assert_eq!(status, 200, "{reply}");
        reply["seq"].as_i64().unwrap()
    }

    fn lines(&self, name: &str) -> Vec<String> {
        let text = fs::read_to_string(self.folder.join(name)).unwrap_or_default();
        assert!(!text.contains("teal"), "the words left the keeper: {text}");
        let rest = |line: &str| line.split_once(' ').unwrap().1.to_owned();
        text.lines().map(rest).collect()
    }
}

fn line(key: &str, seq: i64) -> String {
    format!("owner answer {key} #{seq}: read it with: plangraph owner answers --key {key}")
}

#[test]
fn one_line_for_the_last_state_five_minutes_after_it() {
    let sent = Sent::new();
    let first = sent.save(1, KEY, &["a"], 0);
    sent.tick(1);
    assert!(sent.lines("writer.events").is_empty());
    let last = sent.save(2, KEY, &["b"], first);
    sent.tick(4);
    assert!(sent.lines("writer.events").is_empty());
    sent.tick(6);
    sent.tick(7);
    assert_eq!(sent.lines("writer.events"), [line(KEY, last)]);
    assert!(!sent.folder.join("writer.urgent").exists());
    assert!(!sent.folder.join("overseer.events").exists());
}

#[test]
fn an_asker_that_is_blocked_gets_the_urgent_file_too() {
    let sent = Sent::new();
    {
        let mut keeper = sent.web.keeper();
        let done = json!({"options": [{"id": "done", "label": "Done"}]});
        keeper.item("demo:TASK", "operator_task", done);
        for key in ["demo:TASK", "demo:IDLE"] {
            if key == "demo:IDLE" {
                let choices = keeper.items[KEY]["choices"].clone();
                keeper.item(key, "question", choices);
            }
            keeper.items.get_mut(key).unwrap()["owner"] = json!("writer-3");
        }
        keeper.items.get_mut("demo:TASK").unwrap()["unblocks"] = json!(["demo:NEXT"]);
        let idle = keeper.items.get_mut("demo:IDLE").unwrap();
        idle["choices"]["blocks"] = json!("Nothing: the work goes on without it");
        idle["unblocks"] = json!(["demo:NEXT"]);
    }
    let idle = sent.save(1, "demo:IDLE", &["a"], 0);
    sent.tick(6);
    assert_eq!(sent.lines("writer.events"), [line("demo:IDLE", idle)]);
    assert!(!sent.folder.join("writer.urgent").exists());

    // A finished task of the owner.
    let item = sent.web.keeper().items["demo:TASK"].clone();
    let request = super::support::answer(2, "demo:TASK", &["done"], "", 0).showing(&item);
    let (status, reply) = sent.web.send(&request);
    assert_eq!(status, 200, "{reply}");
    sent.tick(12);
    let task = line("demo:TASK", reply["seq"].as_i64().unwrap());
    assert_eq!(sent.lines("writer.urgent"), std::slice::from_ref(&task));
    assert_eq!(sent.lines("writer.events").last(), Some(&task));
}

#[test]
fn a_restart_delivers_nothing_twice_and_loses_nothing() {
    let sent = Sent::new();
    let seq = sent.save(1, KEY, &["a"], 0);
    // Every tick is one of a service that has just started.
    sent.tick(1);
    sent.tick(6);
    sent.tick(8);
    assert_eq!(sent.lines("writer.events"), [line(KEY, seq)]);
    // Also where the record of what was sent is gone.
    fs::remove_file(sent.folder.join("owner-web.sent.json")).unwrap();
    sent.tick(1);
    sent.tick(9);
    assert_eq!(sent.lines("writer.events"), [line(KEY, seq)]);
}

#[test]
fn a_stop_after_the_urgent_file_was_written_does_not_write_it_again() {
    let sent = Sent::new();
    sent.block();
    let record = sent.folder.join("owner-web.sent.json");
    let before = fs::read(&record).unwrap();
    let urgent = sent.folder.join("writer.urgent");
    let seq = sent.save(1, KEY, &["a"], 0);
    sent.tick(6);
    assert_eq!(sent.lines("writer.urgent"), [line(KEY, seq)]);
    // A wait has taken it and not stored its mark; the service stopped before it kept the line.
    fs::rename(&urgent, sent.folder.join("writer.urgent.taken")).unwrap();
    fs::write(&record, &before).unwrap();
    sent.tick(7);
    assert!(!urgent.exists());
    // The wait is done with it.
    let wait = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["pass", "wait", "--dir"])
        .arg(&sent.folder)
        .arg("writer")
        .output()
        .unwrap();
    assert!(wait.status.success(), "{wait:?}");
    fs::write(&record, &before).unwrap();
    sent.tick(8);
    assert!(!urgent.exists());
    assert_eq!(sent.lines("writer.events"), [line(KEY, seq)]);
}

#[test]
fn a_seen_mark_past_the_end_is_of_an_older_events_file() {
    let sent = Sent::new();
    sent.listen("overseer");
    sent.block();
    fs::write(sent.folder.join("writer.seen"), "9\n").unwrap();
    let seq = sent.save(1, KEY, &["a"], 0);
    sent.tick(6);
    assert_eq!(sent.lines("writer.urgent"), [line(KEY, seq)]);
    sent.tick(42);
    assert_eq!(sent.lines("overseer.events").len(), 1);
}

#[test]
fn a_relative_folder_and_an_unsafe_role_are_refused_and_a_named_overseer_is_told() {
    let sent = Sent::new();
    for (setting, field) in [
        ("pass_dir = \"pass\"\n", "pass_dir"),
        ("overseer_role = \"a/b\"\n", "overseer_role"),
    ] {
        let refusal = sent.config(setting).err().unwrap_or_default();
        assert!(refusal.contains(field), "{setting}: {refusal}");
    }
    sent.web.keeper().items.get_mut(KEY).unwrap()["owner"] = json!("elsewhere-2");
    let seq = sent.save(1, KEY, &["a"], 0);
    sent.listen("lead");
    let named = sent.settings() + "overseer_role = \"lead\"\n";
    sent.delivery(&named)
        .tick(Utc::now() + TimeDelta::minutes(6));
    assert_eq!(sent.lines("lead.events").len(), 1, "{seq}");
    assert!(!sent.folder.join("overseer.events").exists());
}

#[test]
fn the_overseer_gets_the_line_at_once_for_an_asker_that_cannot_be_reached() {
    let sent = Sent::new();
    sent.listen("overseer");
    {
        let mut keeper = sent.web.keeper();
        keeper.items.get_mut(KEY).unwrap()["owner"] = json!("elsewhere-2");
        let choices = keeper.items[KEY]["choices"].clone();
        keeper.item("demo:OWN", "question", choices);
        keeper.items.get_mut("demo:OWN").unwrap()["owner"] = json!("operator");
    }
    let far = sent.save(1, KEY, &["a"], 0);
    let own = sent.save(2, "demo:OWN", &["a"], 0);
    sent.tick(6);
    sent.tick(60);
    let mut lines = sent.lines("overseer.events");
    lines.sort();
    let why =
        |key: &str, seq, why: &str| line(key, seq).replace(": read", &format!(": {why}; read"));
    assert_eq!(
        lines,
        [
            why(
                KEY,
                far,
                "no registered pass listener for elsewhere in this folder"
            ),
            why(
                "demo:OWN",
                own,
                "not delivered, the item names no asking session"
            ),
        ]
    );
    assert!(!sent.folder.join("elsewhere.events").exists());
}

#[test]
fn a_line_not_taken_after_35_minutes_goes_to_the_overseer_once() {
    let sent = Sent::new();
    sent.listen("overseer");
    let seq = sent.save(1, KEY, &["a"], 0);
    sent.tick(6);
    sent.tick(40);
    assert!(sent.lines("overseer.events").is_empty());
    sent.tick(42);
    sent.tick(90);
    let why = "writer has not taken it 35 minutes after delivery";
    assert_eq!(
        sent.lines("overseer.events"),
        [line(KEY, seq).replace(": read", &format!(": {why}; read"))]
    );
}

#[test]
fn the_state_says_saved_delivered_taken_and_told_to_the_owner_only() {
    let sent = Sent::new();
    sent.listen("overseer");
    let socket = serve_with(&sent);
    let state = || call(&socket, &Request::get("/next/api/state")).1;
    let item = sent.web.keeper().items[KEY].clone();
    let save = super::support::answer(1, KEY, &["a"], WORDS, 0).showing(&item);
    let (status, reply) = call(&socket, &save);
    assert_eq!(status, 200, "{reply}");
    let seq = reply["seq"].as_i64().unwrap();
    // The reply says it too, so the page does not wait for its next read.
    assert_eq!(reply["sent"], json!({"seq": seq, "state": "saved"}));
    assert_eq!(state()["sent"][KEY], json!({"seq": seq, "state": "saved"}));
    let at = |now: DateTime<Utc>| json!(now.format("%Y-%m-%dT%H:%M:%SZ").to_string());
    let delivered = at(sent.tick(6));
    assert_eq!(
        state()["sent"][KEY],
        json!({"seq": seq, "state": "delivered", "to": "writer", "at": delivered})
    );
    let told = sent.tick(42);
    assert_eq!(
        state()["sent"][KEY],
        json!({"seq": seq, "state": "overseer"}),
        "{told}"
    );
    fs::write(sent.folder.join("writer.seen"), "1\n").unwrap();
    let taken = at(sent.tick(50));
    assert_eq!(
        state()["sent"][KEY],
        json!({"seq": seq, "state": "taken", "to": "writer", "at": taken})
    );

    let reader = Request::get("/next/api/state").with("Remote-User", "guest");
    let other: Value = call(&socket, &reader).1;
    assert!(other.get("sent").is_none(), "{other}");
}

#[test]
fn a_delivery_that_fails_keeps_the_save_and_is_tried_again() {
    let sent = Sent::new();
    let socket = serve_with(&sent);
    fs::create_dir(sent.folder.join("writer.events")).unwrap();
    let seq = sent.save(1, KEY, &["a"], 0);
    sent.tick(6);
    let state = call(&socket, &Request::get("/next/api/state")).1;
    assert_eq!(state["answers"][KEY]["seq"], seq);
    assert_eq!(state["sent"][KEY]["state"], "saved");
    fs::remove_dir(sent.folder.join("writer.events")).unwrap();
    sent.tick(7);
    assert_eq!(sent.lines("writer.events"), [line(KEY, seq)]);
}

#[test]
fn the_running_service_delivers_by_itself_and_leaves_what_was_saved_before_its_first_start() {
    let sent = Sent::new();
    let row = |key: &str, at: DateTime<Utc>| {
        json!({"from": "owner-web", "to": "demo-lead", "trace_id": "owner-answer", "key": key,
            "body": {"v": 1, "kind": "answer", "login": "owner", "source": "web",
                "at": at.to_rfc3339(), "options": ["a"], "text": WORDS, "replaces": 0,
                "epoch": 1, "question_sha256": "0"}})
    };
    let minutes = |n| Utc::now() - TimeDelta::minutes(n);
    let since = json!({"since": minutes(20).to_rfc3339(), "sent": {}});
    fs::write(sent.folder.join("owner-web.sent.json"), since.to_string()).unwrap();
    let seq = {
        let mut keeper = sent.web.keeper();
        let choices = keeper.items[KEY]["choices"].clone();
        keeper.item("demo:OLD", "question", choices);
        keeper.add_row("owner-web", row("demo:OLD", minutes(60)));
        keeper.add_row("owner-web", row(KEY, minutes(10)))
    };
    let socket = serve_with(&sent);
    let started = Instant::now();
    while sent.lines("writer.events").is_empty() {
        assert!(started.elapsed() < Duration::from_secs(20), "no line");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(sent.lines("writer.events"), [line(KEY, seq)]);
    assert!(!sent.folder.join("overseer.events").exists());
    let state = call(&socket, &Request::get("/next/api/state")).1;
    assert!(state["sent"].get("demo:OLD").is_none(), "{state}");
}

/// A service whose settings name the pass folder, with a reader besides the owner.
fn serve_with(sent: &Sent) -> PathBuf {
    let extra = sent.settings() + "readers = { guest = [\"demo\"] }\n";
    sent.web
        .instance_with("pass", "[\"demo\"]", &extra, own_uid)
}

/// Notice readiness has no effect on the durable save or its answer state.
#[test]
fn owner_web_saves_with_each_notice_destination() {
    for (roles, expected) in [
        (
            &[][..],
            &[
                "pass_dir has no waiting or previously seen role",
                "overseer_role is unknown in pass_dir",
            ][..],
        ),
        (
            &["writer"][..],
            &["overseer_role is unknown in pass_dir"][..],
        ),
        (&["writer", "overseer"][..], &[][..]),
    ] {
        let web = Web::new();
        let pass = web.dir.path().join("pass");
        fs::create_dir(&pass).unwrap();
        for role in roles {
            fs::write(pass.join(format!("{role}.seen")), "0\n").unwrap();
        }
        let (service, log) = web.notice_instance(&pass);
        let diagnostics: Vec<_> = log
            .lines()
            .filter_map(|line| line.strip_prefix("owner-web: "))
            .collect();
        assert_eq!(diagnostics, expected);
        let req = super::support::answer(1, KEY, &["a"], WORDS, 0);
        let (status, reply) = call(&service.socket, &req);
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["sent"], json!({"seq": 1, "state": "saved"}));
        assert_eq!(web.keeper().rows[0]["body"]["text"], WORDS);
    }
}
