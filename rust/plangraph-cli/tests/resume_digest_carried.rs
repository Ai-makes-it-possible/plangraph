//! `plangraph resume-digest` shows the successor what reached its predecessor after the card,
//! and before it what no turn took.
#![cfg(unix)]

use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// An isolated home with its own routing state and transcripts.
struct Home {
    root: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("home")).unwrap();
        fs::create_dir_all(root.path().join("bin")).unwrap();
        Self { root }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
    }

    fn write(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    /// An executable at `relative`, published by the shared fixture writer.
    fn program(&self, relative: &str, body: &str) {
        let path = self.write(relative, "");
        pg_worker_core::executable_test_support::write_executable(&path, body);
    }

    /// A command that sees only this home: no variable of the caller's session reaches it.
    fn command(&self, program: impl AsRef<Path>) -> Command {
        let mut command = Command::new(program.as_ref());
        command
            .env_clear()
            .env("HOME", self.path("home"))
            .env("PATH", self.path("bin"))
            .env("ROUTING_STATE_DIR", self.path("routing"))
            .env("CLAUDE_CONFIG_DIR", self.path("claude"))
            .current_dir(self.root.path());
        command
    }
}

fn session(home: &Home, name: &str, id: &str) {
    home.write(
        &format!("routing/launch/sessions/{name}.json"),
        &json!({"session_name": name, "session_id": id, "cwd": "/work"}).to_string(),
    );
}

fn transcript(home: &Home, id: &str, rows: &[Value]) {
    let mut text = String::from("not json\n");
    for row in rows {
        text.push_str(&format!("{row}\n"));
    }
    home.write(&format!("claude/projects/work/{id}.jsonl"), &text);
}

fn queue(operation: &str, time: &str, content: &str) -> Value {
    json!({"type": "queue-operation", "operation": operation,
        "timestamp": format!("2026-10-31T11:{time}Z"), "content": content})
}

fn message(text: &str) -> String {
    format!(
        r#"<cross-session-message from="peer-id" from-name="peer-0002">{text}</cross-session-message>"#
    )
}

/// The successor's launch record and the card its predecessor wrote at 11:`minute`.
fn carded(home: &Home, record: &str, name: &str, minute: &str) {
    let handoff = home.write("work/handoff.md", "# handoff\n");
    home.write(
        "work/handoff.card.md",
        &format!("# review card · {name} · 2026-10-31T11:{minute}Z\n"),
    );
    home.write(
        &format!("routing/launch/{record}.json"),
        &json!({"session_name": name, "session_id": "new", "handoff": handoff, "cwd": "/work"})
            .to_string(),
    );
}

fn answer(id: &str) -> Value {
    json!({"type": "assistant", "message": {"id": id, "content": [{"type": "text", "text": "ok"}]}})
}

fn page(home: &Home, role: &str, asking: &str) -> String {
    let out = home
        .command(env!("CARGO_BIN_EXE_plangraph"))
        .args(["resume-digest", "--role", role, "--tree"])
        .arg(home.root.path())
        .env("XDG_STATE_HOME", home.path("xdg-state"))
        .env("CLAUDE_CODE_SESSION_ID", asking)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let page = String::from_utf8_lossy(&out.stdout).into_owned();
    page[page.find("== Carried messages").expect(&page)..].to_owned()
}

/// An epoch mtime from a ready snapshot signals an unavailable cutoff, even for a taken input.
#[test]
fn a_ready_card_with_an_unknown_cutoff_keeps_taken_messages() {
    let home = Home::new();
    session(&home, "review-0001", "old");
    carded(&home, "review", "review-0002", "05");
    fs::File::open(home.path("work/handoff.card.md"))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    let text = message("before the unknown cutoff");
    let mut enqueue = queue("enqueue", "01:00.000", &text);
    enqueue["timestamp"] = json!("1969-12-31T23:59:00Z");
    transcript(
        &home,
        "old",
        &[
            enqueue,
            queue("dequeue", "01:01.000", ""),
            json!({"type":"user", "message":{"content":text}}),
            answer("took"),
        ],
    );
    home.program("bin/claude", "#!/bin/sh\nprintf '[]\\n'\n");
    let carried = page(&home, "review", "new");
    assert!(carried.contains("before the unknown cutoff"), "{carried}");
}

/// A confirmed ready handover can deliberately come from below a higher ended counter.
#[test]
fn a_ready_digest_uses_the_exact_predecessor() {
    let home = Home::new();
    let old = "11111111-1111-1111-1111-111111111111";
    session(&home, "review-0001", old);
    session(&home, "review-0002", "ended");
    let handoff = home.write("work/handoff.md", "# handoff\n");
    home.write(
        "routing/launch/review.pending.json",
        &json!({"session_name":"review-0003", "session_id":"new", "cwd":"/work",
            "handoff":handoff, "predecessor_session_id":old})
        .to_string(),
    );
    transcript(&home, "ended", &[answer("ended")]);
    transcript(
        &home,
        old,
        &[queue(
            "enqueue",
            "06:00.000",
            &message("from the ready predecessor"),
        )],
    );
    home.program("bin/claude", "#!/bin/sh\nprintf '[]\\n'\n");
    let carried = page(&home, "review", "new");
    assert!(carried.contains("from review-0001: 1"), "{carried}");
    assert!(carried.contains("from the ready predecessor"), "{carried}");
    session(&home, "review-0000", "earlier");
    transcript(
        &home,
        "earlier",
        &[queue(
            "enqueue",
            "03:00.000",
            &message("before the unanswered predecessor"),
        )],
    );
    let carried = page(&home, "review", "new");
    assert!(
        carried.contains("before the unanswered predecessor"),
        "{carried}"
    );
    assert!(carried.contains("from the ready predecessor"), "{carried}");
}

#[test]
fn a_message_that_no_turn_of_the_predecessor_took_is_carried_in_full() {
    let home = Home::new();
    session(&home, "review-0001", "older");
    session(&home, "review-0002", "old");
    session(&home, "review-0003", "new");
    carded(&home, "review", "review-0003", "05");
    let answered = message("answered-only");
    let injected = message("taken-mid-turn");
    let long = message(&format!("BLOCKED {}\nlast line", "why ".repeat(200)));
    transcript(
        &home,
        "older",
        &[queue("enqueue", "00:00.000", &message("from-long-ago"))],
    );
    let twice = message("sent-twice");
    let after = message("answered-after-the-card");
    let before = [
        queue(
            "enqueue",
            "01:00.000",
            "<task-notification>ignore-me</task-notification>",
        ),
        queue("dequeue", "01:01.000", ""),
        queue("enqueue", "02:00.000", &answered),
        queue("dequeue", "02:01.000", ""),
        json!({"type": "user", "message": {"content": answered}}),
        answer("first"),
        queue("enqueue", "03:00.000", &injected),
        json!({"type": "attachment", "attachment": {"type": "queued_command", "prompt": injected}}),
        queue("remove", "03:01.000", ""),
        answer("running"),
        // After the card a later turn proves nothing.
        queue("enqueue", "06:00.000", &after),
        queue("dequeue", "06:01.000", ""),
        json!({"type": "user", "message": {"content": after}}),
        answer("unrelated"),
        // Delivered as the session stops: only more blocks of the running answer follow.
        queue("enqueue", "07:00.000", &long),
        queue("dequeue", "07:05.000", ""),
        answer("running"),
        json!({"type": "assistant", "isApiErrorMessage": true, "message": {"id": "error"}}),
        queue(
            "enqueue",
            "08:00.000",
            &message(&format!("Bearer {}", "a1".repeat(16))),
        ),
        // A value wrapped with Windows line ends is one value.
        queue(
            "enqueue",
            "08:30.000",
            &message("password=hunt\\\r\nerTwo-wrapped"),
        ),
        // Two equal texts: one row carries one of them, the other still waits.
        queue("dequeue", "08:31.000", ""),
        queue("dequeue", "08:31.000", ""),
        queue("enqueue", "04:00.000", &twice),
        queue("enqueue", "04:00.500", &twice),
        queue("dequeue", "04:01.000", ""),
        json!({"type": "user", "message": {"content": twice}}),
        answer("twice"),
    ];
    transcript(&home, "old", &before);
    let carried = page(&home, "review", "new");
    assert!(
        carried.starts_with("== Carried messages from review-0002: 5\n"),
        "{carried}"
    );
    assert!(
        carried.contains("- 2026-10-31T11:07:00.000Z from peer-0002 [message ")
            && carried.contains(&format!(
                "\n  BLOCKED {}\n  last line\n",
                "why ".repeat(200)
            )),
        "{carried}"
    );
    assert!(
        carried.matches("sent-twice").count() == 1
            && carried.contains("] (a turn followed it; that is no proof it was handled)\n  answered-after-the-card"),
        "{carried}"
    );
    for absent in [
        "erTwo-wrapped",
        "answered-only",
        "taken-mid-turn",
        "ignore-me",
        "from-long-ago",
        "a1a1a1a1",
    ] {
        assert!(!carried.contains(absent), "{absent}: {carried}");
    }
    // Before the successor's own record exists, the newest session is the predecessor.
    std::fs::remove_file(home.path("routing/launch/sessions/review-0003.json")).unwrap();
    assert_eq!(page(&home, "review", "new"), carried);
    // A start that was given up never answered: the session before it is still read.
    session(&home, "review-0003", "given-up");
    session(&home, "review-0004", "new");
    let late = queue(
        "enqueue",
        "09:00.000",
        &message("sent-to-the-given-up-start"),
    );
    transcript(&home, "given-up", &[late]);
    let both = page(&home, "review", "new");
    assert!(
        both.starts_with("== Carried messages from review-0002: 6\n")
            && both.contains("BLOCKED")
            && both.contains("sent-to-the-given-up-start"),
        "{both}"
    );
}

#[test]
fn the_page_is_bounded_and_says_what_it_cannot_read() {
    let home = Home::new();
    assert_eq!(
        page(&home, "build-L1", "new"),
        "== Carried messages\nnote: no predecessor found\n"
    );
    session(&home, "build-L1-0001", "old");
    assert!(page(&home, "build-L1", "new").contains("no transcript of build-L1-0001"));
    let large = |time: &str, word: &str| {
        let text = format!("{word} {}", "zz ".repeat(13_000));
        queue("enqueue", time, &message(&text))
    };
    let rows = [
        large("01:00.000", "first"),
        large("02:00.000", "second"),
        large("03:00.000", "third"),
    ];
    transcript(&home, "old", &rows);
    let carried = page(&home, "build-L1", "new");
    assert!(carried.len() < 66_000, "{}", carried.len());
    // The page is filled with the newest messages.
    assert!(
        carried.contains("2 earlier not shown, see ")
            && carried.contains("old.jsonl")
            && carried.contains("third zz")
            && !carried.contains("first zz"),
        "{}",
        &carried[carried.len() - 200..]
    );
    // The indentation of many short lines counts against the bound.
    let lines = queue("enqueue", "04:00.000", &message(&"x\n".repeat(30_000)));
    transcript(&home, "old", &[lines]);
    let carried = page(&home, "build-L1", "new");
    assert!(carried.len() < 66_000, "{}", carried.len());
}

/// What reaches a predecessor while it is being stopped is read once it has stopped.
#[test]
fn the_digest_waits_for_a_predecessor_that_is_still_running() {
    let home = Home::new();
    session(&home, "review-0001", "old");
    session(&home, "review-0002", "new");
    transcript(&home, "old", &[]);
    let late = queue("enqueue", "05:00.000", &message("sent-while-stopping"));
    let row = home.write("late.jsonl", &format!("{late}\n"));
    let running = home.write(
        "agents.json",
        &json!([{"name": "review-0001", "sessionId": "old", "status": "idle", "pid": std::process::id()}])
            .to_string(),
    );
    // Running at the first look. A message arrives at the second, which finds the session gone,
    // so only a digest that reads after the session has stopped carries it.
    home.program(
        "bin/claude",
        &format!(
            "#!/bin/sh\nif [ -f '{seen}' ]; then /bin/cat '{row}' >> '{transcript}'; echo '[]'; exit 0; fi\n: > '{seen}'\n/bin/cat '{running}'\n",
            seen = home.path("seen").display(),
            row = row.display(),
            transcript = home.path("claude/projects/work/old.jsonl").display(),
            running = running.display(),
        ),
    );
    let carried = page(&home, "review", "new");
    assert!(carried.contains("sent-while-stopping"), "{carried}");
    assert!(!carried.contains("still running"), "{carried}");
}

#[path = "resume_digest_carried/ready.rs"]
mod ready;
