use super::bus::{pending, read_page, spool, Cursor};
use crate::oversight::finding::Severity;
use crate::oversight::probe_fake::FakeProbe;
use serde_json::json;
use std::collections::BTreeSet;
use std::path::Path;

#[test]
fn unanswered_after_ten_minutes_fires() {
    let mut cursor = Cursor::default();
    read_page(&mut cursor, &json!([{"seq":1,"ts":1000000,"msg_id":"ask-1","from":"coord","to":"overseer","body":{"kind":"ASK"}}])).unwrap();
    let live = BTreeSet::from(["overseer".into()]);
    assert!(pending(&cursor, &live, 1599, 600).is_empty());
    let signals = pending(&cursor, &live, 1600, 600);
    assert_eq!(signals[0].severity, Severity::Warn);
    assert_eq!(signals[0].subject, "ask-1");
}

#[test]
fn answered_does_not() {
    let mut cursor = Cursor::default();
    read_page(&mut cursor, &json!([
        {"seq":1,"ts":1000000,"msg_id":"ask-1","from":"coord","to":"overseer","body":{"kind":"ASK"}},
        {"seq":2,"ts":1010000,"msg_id":"reply-1","from":"overseer","to":"coord","body":{"kind":"ANSWER","reply_to":"ask-1"}}
    ])).unwrap();
    assert!(pending(&cursor, &BTreeSet::new(), 2000, 600).is_empty());
}

#[test]
fn old_spool_file_fires() {
    let mut fake = FakeProbe::default();
    fake.file("/fixture/queue/msg.json", 7, 1200, "{\"created\":1000}");
    let rows = spool(&fake, Path::new("/fixture/queue"), "fixture", 1301, 300).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].evidence["oldest_seconds"], 301);
}

/// A partly written file cannot hide an older queued message.
#[test]
fn malformed_spool_entry_keeps_other_overdue_messages_visible() {
    let mut fake = FakeProbe::default();
    fake.file("/fixture/queue/new.json", 1, 1300, "{");
    fake.file("/fixture/queue/old.json", 16, 1300, "{\"created\":1000}");
    let rows = spool(&fake, Path::new("/fixture/queue"), "fixture", 1301, 300).unwrap();
    assert_eq!(rows[0].evidence["overdue"], 1);
}

/// Plain text asks and replies advance the same cursor as structured messages.
#[test]
fn string_body_tracks_asks_and_replies() {
    let mut cursor = Cursor::default();
    let live = BTreeSet::from(["overseer".into()]);
    read_page(&mut cursor, &json!([
        {"seq":1,"ts":1000000,"msg_id":"ask-text","from":"coord","to":"overseer","body":"ASK: investigate"}
    ])).unwrap();
    assert_eq!(pending(&cursor, &live, 1600, 600)[0].subject, "ask-text");
    read_page(
        &mut cursor,
        &json!([
            {"seq":2,"ts":1601000,"from":"overseer","to":"coord","body":"ANSWER: ask-text done"}
        ]),
    )
    .unwrap();
    assert!(pending(&cursor, &live, 1602, 600).is_empty());
    read_page(&mut cursor, &json!([
        {"seq":3,"ts":1000000,"msg_id":"retired-ask","from":"coord","to":"overseer","body":"ASK again"}
    ])).unwrap();
    cursor.expire(1000 + 7 * 24 * 60 * 60 + 1);
    assert!(pending(&cursor, &live, 700_000, 600).is_empty());
}
