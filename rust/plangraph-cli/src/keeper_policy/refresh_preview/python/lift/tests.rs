//! The lift verbs on a real Store: on PostgreSQL where the test database is available, and
//! otherwise on an in-memory SQLite built from the Keeper's own migrations.
use super::super::{claim::tests::keeper_postgres, Object, Python};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_with;
use crate::owner_web::stored_digest;
use serde_json::{json, Value};
use std::cell::Cell;

pub(in super::super) mod world;
use world::{with_keeper, Keeper};

const ALL: [&str; 2] = ["demo:A", "tools:T"];

/// The number of an answer "yes" to the list as `keys` puts it now.
fn listed_and_answered(keeper: &Keeper, keys: &[&str]) -> i64 {
    keeper.list(keys).unwrap();
    keeper.answer(&["yes"], "")
}

/// A refused lift names `cause` and leaves every mark and the event log as they were.
fn refuses(keeper: &Keeper, seq: i64, cause: &str) {
    let events = keeper.events();
    let found = keeper.lift(seq, &[]).unwrap_err();
    assert!(found.starts_with(&format!("{cause}:")), "{cause}: {found}");
    assert_eq!(keeper.events(), events, "{cause}");
    assert!(keeper.marked("demo:A"), "{cause}");
}

#[test]
fn only_the_router_writes_a_list_of_existing_items() {
    with_keeper(
        "only_the_router_writes_a_list_of_existing_items",
        |keeper| {
            let write = |who: &Object<'_>, option: &str, keys: Value| {
                let body = json!({"key": "demo:Q", "option": option, "keys": keys});
                keeper.verb(who, "lift-list", body)
            };
            let worker = keeper.principal("hand", "worker", &["demo"]);
            let refused = write(&worker, "yes", json!(ALL)).unwrap_err();
            assert!(refused.starts_with("forbidden:"), "{refused}");
            let many: Vec<String> = (0..201).map(|n| format!("demo:N{n}")).collect();
            for (option, keys, cause) in [
                ("yes", json!(["demo:NONE"]), "unknown_key"),
                ("never", json!(ALL), "validation"),
                ("yes", json!(["demo:A", "demo:A"]), "validation"),
                ("yes", json!(many), "validation"),
                ("yes", json!("demo:A"), "validation"),
            ] {
                let found = write(&keeper.router, option, keys).unwrap_err();
                assert!(found.starts_with(&format!("{cause}:")), "{cause}: {found}");
            }
            assert_eq!(keeper.read_all(), json!([]));

            let first = keeper.list(&ALL).unwrap();
            let read = keeper.read_all();
            assert_eq!(read[0]["key"], "demo:Q");
            assert_eq!(read[0]["option"], "yes");
            assert_eq!(read[0]["sha256"], first["sha256"]);
            assert_eq!(
                read[0]["items"],
                json!([{"key": "demo:A", "title": "title A"}, {"key": "tools:T", "title": "title T"}])
            );
            let turned = keeper.list(&["tools:T", "demo:A"]).unwrap();
            assert_ne!(turned["sha256"], first["sha256"]);
            keeper.list(&[]).unwrap();
            assert_eq!(keeper.read_all(), json!([]));
            assert_ne!(keeper.list(&ALL).unwrap()["sha256"], first["sha256"]);
            // The routes that the read shares the table with still answer.
            keeper
                .route(&keeper.router, "questions", json!({}))
                .unwrap();
        },
    );
}

#[test]
fn a_keeper_without_an_owner_login_serves_no_lift() {
    with_keeper("a_keeper_without_an_owner_login_serves_no_lift", |keeper| {
        let py = keeper.py;
        let inbox = py.module("plangraph.inbox.routes").unwrap();
        let served = || {
            let reads = inbox.attr("READ_VERBS").unwrap();
            let name = py.text("lift_list").unwrap();
            reads
                .method("__contains__", &[&name])
                .unwrap()
                .truth()
                .unwrap()
        };
        assert!(served());
        let reads = inbox.attr("READ_VERBS").unwrap();
        reads
            .method("discard", &[&py.text("lift_list").unwrap()])
            .unwrap();
        for config in [
            json!({}),
            json!({"lift": {}}),
            json!({"lift": {"owner_login": ""}}),
        ] {
            super::install(py, &config).unwrap();
            assert!(!served(), "{config}");
        }
    });
}

#[test]
fn a_list_edited_after_the_answer_lifts_nothing() {
    with_keeper("a_list_edited_after_the_answer_lifts_nothing", |keeper| {
        let seq = listed_and_answered(keeper, &ALL);
        keeper.list(&["demo:A", "tools:T", "demo:B"]).unwrap();
        refuses(keeper, seq, "list_changed");
        // Removed and written again as it was is another list too.
        keeper.list(&[]).unwrap();
        refuses(keeper, seq, "withdrawn");
        keeper.list(&ALL).unwrap();
        refuses(keeper, seq, "list_changed");

        let seq = keeper.answer(&["yes"], "");
        keeper.edit(json!({"description": "Why: another question now"}));
        refuses(keeper, seq, "question_changed");
        // The option keeps its id and says something else.
        let seq = listed_and_answered(keeper, &ALL);
        let choices = json!({"options": [{"id": "yes", "label": "Keep every mark"},
            {"id": "some", "label": "Some"}]});
        keeper.edit(json!({ "choices": choices }));
        refuses(keeper, seq, "question_changed");
        // Edited between the list and the answer: the list was written for another question.
        keeper.list(&ALL).unwrap();
        keeper.edit(json!({"description": "Why: edited before the answer"}));
        let seq = keeper.answer(&["yes"], "");
        refuses(keeper, seq, "question_changed");
    });
}

#[test]
fn some_and_free_text_lift_nothing() {
    with_keeper("some_and_free_text_lift_nothing", |keeper| {
        keeper.list(&ALL).unwrap();
        for (options, text, cause) in [
            (&["some"][..], "", "other_option"),
            (&["yes", "some"][..], "", "other_option"),
            (&[][..], "yes, lift all of them", "other_option"),
            (&["yes"][..], "but not the first", "has_text"),
            (&["yes"][..], " ", "has_text"),
        ] {
            let seq = keeper.answer(options, text);
            refuses(keeper, seq, cause);
        }
    });
}

#[test]
fn each_wrong_answer_is_refused_with_its_cause() {
    with_keeper("each_wrong_answer_is_refused_with_its_cause", |keeper| {
        let unlisted = keeper.answer(&["yes"], "");
        refuses(keeper, unlisted, "no_list");
        refuses(keeper, 1_000_000, "not_owner");

        keeper.list(&ALL).unwrap();
        // An answer of a service that stores no hash lifts nothing once a list exists.
        let mut legacy = keeper.body(&["yes"], "");
        legacy.as_object_mut().unwrap().remove("lift_sha256");
        let legacy = keeper.post(&keeper.service, "owner-web", legacy);
        refuses(keeper, legacy, "list_changed");
        // The body of an answer of the owner, posted by someone else.
        let forged = keeper.post(&keeper.router, "lift-router", keeper.body(&["yes"], ""));
        refuses(keeper, forged, "not_owner");
        let mut other = keeper.body(&["yes"], "");
        other["login"] = json!("visitor");
        let other = keeper.post(&keeper.service, "owner-web", other);
        refuses(keeper, other, "not_owner");

        let old = keeper.answer(&["yes"], "");
        keeper.answer(&["some"], "");
        refuses(keeper, old, "replaced");

        let seq = keeper.answer(&["yes"], "");
        let named = keeper.lift(seq, &["demo:D"]).unwrap_err();
        assert!(named.starts_with("not_in_list:"), "{named}");
        let worker = keeper.principal("hand", "worker", &["demo"]);
        let body = json!({"answer": seq, "keys": []});
        let refused = keeper.verb(&worker, "lift", body).unwrap_err();
        assert!(refused.starts_with("forbidden:"), "{refused}");
        assert!(keeper.marked("demo:A") && keeper.events() == 0);

        keeper.cancel("demo:Q");
        refuses(keeper, seq, "withdrawn");
    });
}

#[test]
fn one_event_per_item_and_integrity_holds() {
    with_keeper("one_event_per_item_and_integrity_holds", |keeper| {
        keeper
            .list(&["demo:A", "demo:B", "demo:C", "demo:D", "tools:T"])
            .unwrap();
        let seq = keeper.answer(&["yes"], "");
        keeper.cancel("demo:B");
        // Moved after it was listed and answered: it is the same item.
        keeper.rehome("demo:C", "moved");

        let some = keeper.lift(seq, &["demo:A"]).unwrap();
        assert_eq!(some["lifted"], json!(["demo:A"]));
        assert!(keeper.marked("tools:T"));
        let all = keeper.lift(seq, &[]).unwrap();
        assert_eq!(all["lifted"], json!(["moved:C", "tools:T"]));
        assert_eq!(all["unchanged"], json!(["demo:A", "demo:D"]));
        assert_eq!(all["closed"], json!(["demo:B"]));
        for key in ["demo:A", "moved:C", "tools:T"] {
            assert!(!keeper.marked(key), "{key}");
            assert_eq!(keeper.kind_sets(key), vec![json!(seq)], "{key}");
        }
        let payload = json!({"kind": "lane", "was": "lane", "wait": keeper.show("tools:T")["wait"],
            "operator": false, "answer_seq": seq});
        assert_eq!(keeper.payloads("tools:T"), vec![payload]);
        assert_eq!(keeper.show("tools:T")["waits_on_operator"], false);
        assert_eq!(keeper.lift(seq, &[]).unwrap()["lifted"], json!([]));
        assert_eq!(keeper.events(), 3);
        // A mark set again is a new one; the answer that lifted the old one does not take it.
        keeper.mark_again("demo:A");
        assert_eq!(keeper.lift(seq, &[]).unwrap()["lifted"], json!([]));
        assert!(keeper.marked("demo:A"));
        assert_eq!(keeper.integrity(), json!([]));
    });
}

#[test]
fn a_replay_takes_no_mark_set_after_the_first_lift() {
    with_keeper(
        "a_replay_takes_no_mark_set_after_the_first_lift",
        |keeper| {
            // D has no mark when the answer is lifted first.
            let seq = listed_and_answered(keeper, &["demo:A", "demo:D"]);
            let first = keeper.lift(seq, &[]).unwrap();
            assert_eq!(first["lifted"], json!(["demo:A"]));
            assert_eq!(first["unchanged"], json!(["demo:D"]));
            keeper.mark_again("demo:D");
            let again = keeper.lift(seq, &[]).unwrap();
            assert_eq!(again["lifted"], json!([]));
            assert_eq!(again["unchanged"], json!(["demo:A", "demo:D"]));
            assert!(keeper.marked("demo:D"));
            assert_eq!(keeper.kind_sets("demo:A"), vec![json!(seq)]);
            // The one event of D is the new mark itself, which names no answer.
            assert_eq!(keeper.kind_sets("demo:D"), vec![Value::Null]);
            // A new answer is a new word of the owner.
            let next = keeper.answer(&["yes"], "");
            assert_eq!(keeper.lift(next, &[]).unwrap()["lifted"], json!(["demo:D"]));
        },
    );
}

#[test]
fn an_answer_with_a_hash_is_stored_only_over_the_list_in_effect() {
    let name = "an_answer_with_a_hash_is_stored_only_over_the_list_in_effect";
    with_keeper(name, |keeper| {
        let save = |from: &str, body: &Value, id: &str| {
            let message = json!({"from": from, "to": "desk", "trace_id": "owner-answer",
                "key": "demo:Q", "body": body, "msg_id": id});
            keeper.verb(&keeper.service, "lift-answer", json!({"message": message}))
        };
        keeper.list(&ALL).unwrap();
        let stale = keeper.body(&["yes"], "");
        keeper.list(&["tools:T"]).unwrap();
        let refused = save("owner-web", &stale, "one").unwrap_err();
        assert!(refused.starts_with("list_changed:"), "{refused}");
        assert_eq!(keeper.answers(), 0);
        // What `post_message` refuses stays refused, and the transaction is over after it.
        let fresh = keeper.body(&["yes"], "");
        let refused = save("somebody", &fresh, "two").unwrap_err();
        assert!(refused.starts_with("forbidden:"), "{refused}");
        assert_eq!(keeper.answers(), 0);

        let row = save("owner-web", &fresh, "three").unwrap();
        assert_eq!(save("owner-web", &fresh, "three").unwrap(), row);
        assert_eq!(keeper.answers(), 1);
        let seq = row["row"]["seq"].as_i64().unwrap();
        assert_eq!(keeper.lift(seq, &[]).unwrap()["lifted"], json!(["tools:T"]));
    });
}

#[test]
fn a_hidden_answer_lifts_nothing() {
    with_keeper("a_hidden_answer_lifts_nothing", |keeper| {
        let seq = listed_and_answered(keeper, &ALL);
        let newer = json!({"v": 2, "login": "owner", "replaces": seq, "new_field": 1});
        let hidden = keeper.post(&keeper.service, "owner-web", newer);
        refuses(keeper, seq, "replaced");
        refuses(keeper, hidden, "replaced");
        // A row that cannot be read and names another row replaced nothing.
        let seq = keeper.answer(&["yes"], "");
        let stray = json!({"v": 2, "login": "owner", "replaces": 999_999});
        keeper.post(&keeper.service, "owner-web", stray);
        assert_eq!(keeper.lift(seq, &[]).unwrap()["lifted"], json!(ALL));
    });
}

#[test]
fn a_list_over_two_projects_is_read_only_with_access_to_every_key() {
    with_keeper(
        "a_list_over_two_projects_is_read_only_with_access_to_every_key",
        |keeper| {
            let worker = keeper.principal("pw", "phase-worker", &["demo"]);
            let read = |who: &Object<'_>, key: Option<&str>| keeper.read(who, key);
            let hidden = |key: Option<&str>| {
                let found = read(&worker, key).unwrap_err();
                assert!(found.starts_with("key_not_readable:"), "{key:?}: {found}");
                for name in ["tools", "moved", "elsewhere", "demo:", "project"] {
                    assert!(!found.contains(name), "{found}");
                }
            };
            keeper.list(&ALL).unwrap();
            let whole = read(&keeper.service, Some("demo:Q")).unwrap();
            assert_eq!(whole[0]["items"].as_array().unwrap().len(), 2);
            hidden(Some("demo:Q"));
            hidden(None);

            keeper.list(&["demo:A"]).unwrap();
            let own = read(&worker, Some("demo:Q")).unwrap();
            assert_eq!(
                own[0]["items"],
                json!([{"key": "demo:A", "title": "title A"}])
            );

            // Listed first and then moved: the live key decides, for both callers.
            keeper.rehome("demo:A", "moved");
            hidden(Some("demo:Q"));
            hidden(None);
            let shown = read(&keeper.service, Some("demo:Q")).unwrap();
            assert_eq!(shown[0]["items"][0]["key"], "moved:A");

            // The question moves too; its list follows, and its old name is no way in.
            keeper.list(&["demo:D"]).unwrap();
            keeper.rehome("demo:Q", "elsewhere");
            hidden(Some("demo:Q"));
            hidden(Some("elsewhere:Q"));
            let shown = read(&keeper.service, Some("demo:Q")).unwrap();
            assert_eq!(shown[0]["key"], "elsewhere:Q");
            assert_eq!(shown[0]["items"][0]["key"], "demo:D");
        },
    );
}
