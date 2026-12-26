use super::bus::{pending, read_page, spool, Cursor};
use crate::oversight::finding::Severity;
use crate::oversight::probe_fake::FakeProbe;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[test]
fn unanswered_after_ten_minutes_fires() {
    let mut cursor = Cursor::default();
    read_page(&mut cursor, &json!([{"seq":1,"ts":1000000,"msg_id":"ask-1","from":"coord","to":"overseer","body":{"kind":"ASK"}}]), &BTreeMap::new()).unwrap();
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
    ]), &BTreeMap::new()).unwrap();
    assert!(pending(&cursor, &BTreeSet::new(), 2000, 600).is_empty());
}

/// Signed asks use host senders, and Keeper receipts link to sequence numbers.
#[test]
fn signed_grouped_asks_clear_on_verified_receipts_or_linked_replies() {
    let mut cursor = Cursor::default();
    let routes = BTreeMap::from([
        ("router".into(), "fixture-source".into()),
        ("overseer".into(), "fixture-destination".into()),
    ]);
    let asks = json!([
        {"seq":1,"ts":1000000,"msg_id":"ask-1","from":"fixture-source","to":"overseer",
         "body":{"text":"ASK-GROUP overseer | sample | 1 item(s)"},"delivery":"unconfirmed"},
        {"seq":2,"ts":1000000,"msg_id":"ask-2","from":"fixture-source","to":"overseer",
         "body":{"text":"GO-REQ project head"},"delivery":"unconfirmed"},
        {"seq":3,"ts":1000000,"msg_id":"ask-3","from":"fixture-source","to":"overseer",
         "body":{"text":"ASK: already acknowledged"},"delivery":"confirmed"}
    ]);
    read_page(&mut cursor, &asks, &routes).unwrap();
    let outstanding = |cursor: &Cursor| {
        pending(cursor, &BTreeSet::new(), 2000, 600)
            .into_iter()
            .map(|signal| signal.subject)
            .collect::<Vec<_>>()
    };
    assert_eq!(outstanding(&cursor), ["ask-1", "ask-2"]);
    let replies = json!([
        {"seq":4,"from":"fixture-unrelated","to":"router","body":{"text":"GO ask-2"}},
        {"seq":5,"from":"fixture-destination","to":"bus-ack","trace_id":"ack:1","body":{"ack":1}}
    ]);
    read_page(&mut cursor, &replies, &routes).unwrap();
    assert_eq!(outstanding(&cursor), ["ask-2"]);
    read_page(
        &mut cursor,
        &json!([
            {"seq":6,"from":"fixture-destination","to":"router","body":{"text":"GO ask-2"}}
        ]),
        &routes,
    )
    .unwrap();
    assert!(outstanding(&cursor).is_empty());
}

#[test]
fn old_spool_file_fires() {
    let mut fake = FakeProbe::default();
    fake.file("/fixture/queue/msg.json", 7, 1200, "{\"created\":1000}");
    let rows = spool(&fake, Path::new("/fixture/queue"), "fixture", 1301, 300).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].evidence["oldest_seconds"], 301);
}

/// An entry a killed oversight run left in its staging folder is part of the backlog.
#[test]
fn a_staged_message_counts_as_backlog() {
    let mut fake = FakeProbe::default();
    let staged = "/fixture/queue/oversight/left.json";
    fake.file(staged, 3, 1300, "{\"created\":1000}");
    let attempt = Path::new("/fixture/queue/oversight/attempt-killed");
    fake.file(attempt.to_str().unwrap(), 4, 1300, "");
    let metadata = &mut fake.files.get_mut(attempt).unwrap().0;
    metadata.file = false;
    metadata.dir = true;
    fake.file(
        "/fixture/queue/oversight/attempt-killed/nested.json",
        5,
        1300,
        "{\"created\":1000}",
    );
    let rows = spool(&fake, Path::new("/fixture/queue"), "fixture", 1301, 300).unwrap();
    assert_eq!(rows[0].evidence["overdue"], 2);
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
    ]), &BTreeMap::new()).unwrap();
    assert_eq!(pending(&cursor, &live, 1600, 600)[0].subject, "ask-text");
    read_page(
        &mut cursor,
        &json!([
            {"seq":2,"ts":1601000,"from":"overseer","to":"coord","body":"ANSWER: ask-text done"}
        ]),
        &BTreeMap::new(),
    )
    .unwrap();
    assert!(pending(&cursor, &live, 1602, 600).is_empty());
    read_page(&mut cursor, &json!([
        {"seq":3,"ts":1000000,"msg_id":"retired-ask","from":"coord","to":"overseer","body":"ASK again"}
    ]), &BTreeMap::new()).unwrap();
    cursor.expire(1000 + 7 * 24 * 60 * 60 + 1);
    assert!(pending(&cursor, &live, 700_000, 600).is_empty());
}
