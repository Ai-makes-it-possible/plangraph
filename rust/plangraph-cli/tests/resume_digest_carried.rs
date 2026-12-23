//! `plangraph resume-digest` shows the successor the messages no turn of its predecessor took.
#![cfg(unix)]

#[path = "support/handoff_card.rs"]
mod handoff_card;

use handoff_card::Home;
use serde_json::{json, Value};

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

#[test]
fn a_message_that_no_turn_of_the_predecessor_took_is_carried_in_full() {
    let home = Home::new();
    session(&home, "review-0001", "older");
    session(&home, "review-0002", "old");
    session(&home, "review-0003", "new");
    let answered = message("answered-only");
    let injected = message("taken-mid-turn");
    let long = message(&format!("BLOCKED {}\nlast line", "why ".repeat(200)));
    transcript(
        &home,
        "older",
        &[queue("enqueue", "00:00.000", &message("from-long-ago"))],
    );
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
    ];
    transcript(&home, "old", &before);
    let carried = page(&home, "review", "new");
    assert!(
        carried.starts_with("== Carried messages from review-0002: 2\n"),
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
    for absent in [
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
        both.starts_with("== Carried messages from review-0002: 3\n")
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
    let large = queue("enqueue", "01:00.000", &message(&"zz ".repeat(13_000)));
    transcript(&home, "old", &[large.clone(), large.clone(), large]);
    let carried = page(&home, "build-L1", "new");
    assert!(carried.len() < 66_000, "{}", carried.len());
    assert!(
        carried.contains("2 more, see ") && carried.contains("old.jsonl"),
        "{}",
        &carried[carried.len() - 200..]
    );
}
