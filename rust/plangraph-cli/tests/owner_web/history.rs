//! WEB-QUESTIONS-HISTORY H1: when the Keeper recorded the end of an item, and who did.
use super::support::{Request, Web};
use serde_json::json;
use std::time::Duration;

fn entry(seq: i64, kind: &str, key: &str, ts: &str, by: &str) -> serde_json::Value {
    json!({"seq": seq, "type": kind, "key": key, "ts": ts, "by": by, "title": "t"})
}

/// Asked until the reply is as `wanted`, for at most ten seconds; the last reply either way.
fn until(
    read: &impl Fn() -> (u16, serde_json::Value),
    wanted: impl Fn(&serde_json::Value) -> bool,
) -> (u16, serde_json::Value) {
    for _ in 0..100 {
        let reply = read();
        if wanted(&reply.1) {
            return reply;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    read()
}

#[test]
fn the_latest_answer_and_cancellation_of_each_item_under_its_key_in_effect() {
    let web = Web::new();
    {
        let mut keeper = web.keeper();
        keeper.changes = vec![
            entry(1, "created", "demo:A", "2030-01-01T00:00:00Z", "desk"),
            entry(2, "answered", "demo:OLD", "2030-01-02T00:00:00Z", "first"),
            entry(3, "cancelled", "demo:B", "2030-01-03T00:00:00Z", "desk"),
            entry(4, "answered", "demo:OLD", "2030-01-04T00:00:00Z", "desk"),
            entry(5, "closed", "demo:C", "2030-01-05T00:00:00Z", "desk"),
            json!({"seq": 6, "type": "restart", "ts": "2030-01-06T00:00:00Z"}),
        ];
        keeper.aliases.insert("demo:OLD".into(), "demo:NEW".into());
    }
    let (status, mut reply) = web.send(&Request::get("/next/api/history"));
    assert_eq!(status, 200, "{reply}");
    let read_at = reply.as_object_mut().unwrap().remove("read_at");
    assert!(read_at.is_some_and(|at| at.is_string()), "{reply}");
    assert_eq!(
        reply,
        json!({"items": {
            "demo:B": {"cancelled": {"at": "2030-01-03T00:00:00Z", "by": "desk"}},
            "demo:NEW": {"answered": {"at": "2030-01-04T00:00:00Z", "by": "desk"}},
        }})
    );
}

#[test]
fn another_login_than_the_owners_gets_none_of_it() {
    let web = Web::new();
    let request = Request::get("/next/api/history").with("Remote-User", "guest");
    let (status, reply) = web.send(&request);
    assert_eq!(status, 403, "{reply}");
    assert!(reply.get("items").is_none(), "{reply}");
}

#[test]
fn within_30_seconds_a_second_request_reads_nothing_and_gets_what_is_held() {
    let web = Web::new();
    web.keeper().changes = vec![entry(
        4,
        "answered",
        "demo:A",
        "2030-01-02T00:00:00Z",
        "desk",
    )];
    let read = || web.send(&Request::get("/next/api/history")).1;
    let first = read();
    assert_eq!(first["items"]["demo:A"]["answered"]["by"], "desk");
    web.keeper().changes.push(entry(
        7,
        "cancelled",
        "demo:B",
        "2030-01-03T00:00:00Z",
        "desk",
    ));
    assert_eq!(read(), first);
    assert_eq!(web.keeper().changelog_reads, [0]);
}

#[test]
fn the_old_names_are_asked_for_before_the_change_log_is_read() {
    let web = Web::new();
    web.keeper().changelog_delay = Some(Duration::from_secs(4));
    assert_eq!(web.send(&Request::get("/next/api/history")).0, 200);
    let asked = web.keeper().asked.clone();
    let at = |path: &str| asked.iter().position(|asked| asked == path);
    assert!(at("/v1/aliases") < at("/v1/changelog"), "{asked:?}");
}

#[test]
fn a_long_first_reading_is_said_to_be_loading_and_is_not_waited_for() {
    let web = Web::new();
    web.keeper().changes = vec![entry(
        4,
        "answered",
        "demo:A",
        "2030-01-02T00:00:00Z",
        "desk",
    )];
    // The reading lasts until the save and the state have returned, however slow the host is: a
    // reply that waited for its end could not come.
    web.keeper().changelog_held = true;
    let read = || web.send(&Request::get("/next/api/history"));
    assert_eq!(read(), (200, json!({"items": {}, "loading": true})));
    // Asked again while it reads, it starts no second reading; a save goes on meanwhile.
    assert_eq!(read().1["loading"], true);
    assert_eq!(web.answer(1, "demo:ASK", &["a"], "", 0).0, 200);
    assert!(web.state()["answers"]["demo:ASK"].is_object());
    web.keeper().changelog_held = false;
    let (_, reply) = until(&read, |reply| reply.get("loading").is_none());
    assert_eq!(
        reply["items"]["demo:A"]["answered"]["by"], "desk",
        "{reply}"
    );
    assert_eq!(web.keeper().changelog_reads, [0]);
}

#[test]
fn a_first_reading_that_fails_is_no_past_still_loading() {
    let web = Web::new();
    web.keeper().changelog_broken = true;
    let read = || web.send(&Request::get("/next/api/history"));
    assert_eq!(read().0, 504);
    // Not read again so soon, whoever asks; `history.rs` tests when it is.
    web.keeper().changelog_broken = false;
    assert_eq!(read().0, 504);
    let scans = web
        .keeper()
        .asked
        .iter()
        .filter(|a| *a == "/v1/changelog")
        .count();
    assert_eq!(scans, 1);
}

#[test]
fn a_first_reading_that_fails_after_an_entry_keeps_it_and_is_not_still_loading() {
    let web = Web::new();
    web.keeper().changes = vec![entry(
        4,
        "answered",
        "demo:A",
        "2030-01-02T00:00:00Z",
        "desk",
    )];
    web.keeper().changelog_headless = true;
    let read = || web.send(&Request::get("/next/api/history"));
    let (status, reply) = until(&read, |reply| reply.get("failed").is_some());
    assert_eq!((status, &reply["failed"]), (200, &json!(true)), "{reply}");
    assert!(reply.get("loading").is_none(), "{reply}");
    assert_eq!(reply["items"]["demo:A"]["answered"]["by"], "desk");
}

#[test]
fn a_later_reading_that_fails_is_said_with_what_is_still_held() {
    let web = Web::new();
    web.keeper().changes = vec![entry(
        4,
        "answered",
        "demo:A",
        "2030-01-02T00:00:00Z",
        "desk",
    )];
    let read = || web.send(&Request::get("/next/api/history"));
    let (status, first) = until(&read, |reply| reply.get("loading").is_none());
    assert_eq!(status, 200, "{first}");
    assert!(first.get("failed").is_none(), "{first}");
    web.keeper().changelog_broken = true;
    // The service reads again only after this long.
    std::thread::sleep(Duration::from_secs(30));
    let (status, reply) = until(&read, |reply| reply.get("failed").is_some());
    assert_eq!((status, &reply["failed"]), (200, &json!(true)), "{reply}");
    assert_eq!(
        (&reply["items"], &reply["read_at"]),
        (&first["items"], &first["read_at"])
    );
}

/// The change log route has no page size, and one answer of it is read only up to the limit of
/// the keeper client: the next reading goes on after the last whole entry.
#[test]
fn a_history_larger_than_one_answer_the_client_takes_is_read_to_its_end() {
    let web = Web::new();
    let title = "t".repeat(1 << 20);
    web.keeper().changes = (1..=70)
        .map(|seq| {
            let mut entry = entry(
                seq,
                "answered",
                &format!("demo:ITEM-{seq}"),
                "2030-01-02T00:00:00Z",
                "desk",
            );
            entry["title"] = json!(title);
            entry
        })
        .collect();
    let read = || web.send(&Request::get("/next/api/history"));
    let mut reply = read();
    for _ in 0..600 {
        if reply.0 != 200 || reply.1.get("loading").is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        reply = read();
    }
    assert_eq!(reply.0, 200, "{}", reply.1);
    assert_eq!(reply.1["items"].as_object().unwrap().len(), 70);
    let reads = web.keeper().changelog_reads.clone();
    assert!(
        reads.len() == 2 && reads[0] == 0 && reads[1] > 0,
        "{reads:?}"
    );
}
