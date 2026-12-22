//! A request that comes again, a keeper that misbehaves and items with several answers.
use super::support::{answer, Fault, Web};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const USED: &str = "request_id was used for something else";

#[test]
fn a_repeat_is_answered_from_its_stored_row() {
    let web = Web::new();
    web.keeper()
        .aliases
        .insert("demo:OLD".into(), "demo:ASK".into());
    assert_eq!(web.answer(1, "demo:OLD", &["a"], "", 0).0, 200);
    let repeat = |key: &str| {
        let (status, body) = web.answer(1, key, &["a"], "", 0);
        assert_eq!(
            (status, &body["saved"], &body["seq"]),
            (200, &json!(true), &json!(1)),
            "{key}: {body}"
        );
    };
    repeat("demo:OLD");

    // The item moves to another name.
    web.keeper().rename("demo:ASK", "demo:NEW");
    repeat("demo:ASK");
    repeat("demo:OLD");

    // The lookup of the item fails.
    web.keeper().items.clear();
    repeat("demo:ASK");

    // Other content under the same id, also for an item that does not exist.
    for other in [
        answer(1, "demo:NONE", &["a"], "", 0),
        answer(1, "demo:ASK", &["b"], "", 0),
        answer(1, "", &["a"], "", 0),
    ] {
        let (status, body) = web.send(&other);
        assert_eq!((status, &body["reason"]), (409, &json!(USED)), "{body}");
    }
    assert_eq!(web.keeper().posts, 1);
}

#[test]
fn a_second_writer_of_one_request_id_gets_409() {
    let web = Web::new();
    web.keeper().fault = Some(Fault::Rival);
    let (status, body) = web.answer(1, "demo:ASK", &["a"], "mine", 0);
    assert_eq!((status, &body["reason"]), (409, &json!(USED)), "{body}");
}

#[test]
fn a_row_of_another_request_is_not_read_back() {
    let web = Web::new();
    assert_eq!(web.answer(1, "demo:ASK", &["a"], "", 0).0, 200);
    web.keeper().blind = true;
    let (status, body) = web.answer(2, "demo:ASK", &["a"], "", 0);
    assert_eq!(
        (status, &body["saved"]),
        (409, &json!(false)),
        "the row of request 1: {body}"
    );
    web.keeper().fault = Some(Fault::Lose);
    let (status, body) = web.answer(3, "demo:ASK", &["b"], "", 1);
    assert_eq!((status, &body["unknown"]), (504, &json!(true)), "{body}");
    let (status, body) = web.answer(4, "demo:ASK", &["b"], "", 1);
    assert_eq!((status, &body["saved"]), (200, &json!(true)), "{body}");
}

#[test]
fn a_retry_that_meets_its_own_row_in_the_chain_is_saved() {
    let web = Web::new();
    web.keeper().fault = Some(Fault::Park);
    assert_eq!(web.answer(1, "demo:ASK", &["a"], "", 0).0, 504);
    // The first request commits after the retry looked for its row.
    web.keeper().deliver_after_lookup = true;
    let (status, body) = web.answer(1, "demo:ASK", &["a"], "", 0);
    assert_eq!(
        (status, &body["saved"], &body["seq"]),
        (200, &json!(true), &json!(1)),
        "{body}"
    );
    assert_eq!(web.keeper().posts, 1);
}

#[test]
fn an_item_that_moves_during_a_repeat_is_still_the_same_item() {
    let web = Web::new();
    web.keeper()
        .aliases
        .insert("demo:OLD".into(), "demo:ASK".into());
    assert_eq!(web.answer(1, "demo:OLD", &["a"], "", 0).0, 200);
    web.keeper().after_read = Some(|keeper| keeper.rename("demo:ASK", "demo:NEW"));
    let (status, body) = web.answer(1, "demo:OLD", &["a"], "", 0);
    assert_eq!((status, &body["saved"]), (200, &json!(true)), "{body}");
    assert!(web.keeper().items.contains_key("demo:NEW"));
}

#[test]
fn a_row_that_arrives_before_a_refusal_answers_the_repeat() {
    let changes: [fn(&mut Value); 2] = [
        |item| item["title"] = json!("Another question"),
        |item| item["state"] = json!("done"),
    ];
    for change in changes {
        let web = Web::new();
        web.keeper().fault = Some(Fault::Park);
        let request = answer(1, "demo:ASK", &["a"], "", 0);
        assert_eq!(web.send(&request).0, 504);
        {
            let mut keeper = web.keeper();
            keeper.rename("demo:ASK", "demo:NEW");
            change(keeper.items.get_mut("demo:NEW").unwrap());
            // The first request commits under the old key while the repeat reads the item.
            keeper.deliver_after_lookup = true;
        }
        let (status, body) = web.send(&request);
        assert_eq!(
            (status, &body["saved"], &body["seq"]),
            (200, &json!(true), &json!(1)),
            "{body}"
        );
        assert_eq!(web.keeper().posts, 1);
    }
}

#[test]
fn a_repeat_waits_for_its_first_request() {
    let web = Web::new();
    web.keeper().fault = Some(Fault::Hold);
    let request = answer(1, "demo:ASK", &["a"], "", 0);
    std::thread::scope(|scope| {
        let first = scope.spawn(|| web.send(&request));
        while web.keeper().posts == 0 {
            std::thread::sleep(Duration::from_millis(10));
        }
        web.keeper().items.get_mut("demo:ASK").unwrap()["title"] = json!("Another question");
        // A read does not wait for a write.
        assert_eq!(web.state()["answers"], json!({}));
        let second = scope.spawn(|| web.send(&request));
        std::thread::sleep(Duration::from_secs(1));
        assert!(!second.is_finished(), "the repeat did not wait");
        web.keeper().deliver_parked();
        for reply in [first, second] {
            let (status, body) = reply.join().unwrap();
            assert_eq!(
                (status, &body["saved"], &body["seq"]),
                (200, &json!(true), &json!(1)),
                "{body}"
            );
        }
    });
    assert_eq!(web.keeper().posts, 1);
}

#[test]
fn a_blocked_keeper_ends_in_unknown() {
    let web = Web::new();
    web.keeper().fault = Some(Fault::Block);
    let started = Instant::now();
    let reply = web.answer(1, "demo:ASK", &["a"], "", 0);
    assert_eq!(reply, (504, json!({"saved": false, "unknown": true})));
    assert!(started.elapsed() < Duration::from_secs(15), "{reply:?}");
}

#[test]
fn several_answers_need_the_field_or_the_line() {
    let web = Web::new();
    let options = json!([{"id": "a", "label": "A"}, {"id": "b", "label": "B"}]);
    let yes = "Why: x\nDecision parts:\n  Kind: pick\n  Several answers: yes\n";
    let cases = [
        (yes, None, 200),
        ("Decision parts:\nSeveral answers: yes", None, 200),
        (yes, Some(false), 422),
        ("Decision parts:\nSeveral answers: no", None, 422),
        ("Decision parts:\nSeveral answers: Yes please", None, 422),
        (
            "Decision parts:\nSeveral answers: yes\nSeveral answers: yes",
            None,
            422,
        ),
        ("Several answers: yes\nDecision parts:\n", None, 422),
        ("Several answers: yes", None, 422),
        ("", Some(true), 200),
        (
            "Decision parts:\nSeveral answers: yes\n\nmore text",
            None,
            200,
        ),
        (
            "Decision parts:\nSeveral answers: yes\n\nSeveral answers: no",
            None,
            200,
        ),
        ("Decision parts:\n\nSeveral answers: yes", None, 422),
        (
            "Decision parts:\nKind: pick\n  \nSeveral answers: yes",
            None,
            422,
        ),
        (
            "Decision parts:\nSeveral answers: yes\n\nDecision parts:\n",
            None,
            422,
        ),
    ];
    for (number, (description, field, expected)) in cases.into_iter().enumerate() {
        let key = format!("demo:M{number}");
        let mut choices = json!({"options": options});
        if let Some(field) = field {
            choices["multiple"] = json!(field);
        }
        {
            let mut keeper = web.keeper();
            keeper.item(&key, "question", choices);
            keeper.items.get_mut(&key).unwrap()["description"] = json!(description);
        }
        let (status, body) = web.answer(10 + number as u64, &key, &["a", "b"], "", 0);
        assert_eq!(status, expected, "{description:?} {field:?}: {body}");
    }
}
