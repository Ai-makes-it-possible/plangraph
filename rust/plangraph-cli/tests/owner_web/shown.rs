//! The page names what it showed of a question; an answer to another text is not saved.
use super::support::{answer, Web};
use serde_json::{json, Value};

/// Set title and description of the stub's question and return it.
fn worded(web: &Web) -> Value {
    let mut keeper = web.keeper();
    let item = keeper.items.get_mut("demo:ASK").unwrap();
    item["title"] = json!("Which?");
    item["description"] = json!("Why: pick one");
    item["choices"]["default"] = json!("a");
    item["choices"]["options"][0]["consequence"] = json!("Reads well");
    item.clone()
}

#[test]
fn a_question_that_changed_since_it_was_shown_is_not_answered() {
    let changes: [fn(&mut Value); 6] = [
        |item| item["title"] = json!("Which one?"),
        |item| item["description"] = json!("Why: pick the other"),
        |item| item["choices"]["default"] = json!("b"),
        |item| item["choices"]["options"][0]["label"] = json!("Another"),
        |item| item["choices"]["options"][0]["consequence"] = Value::Null,
        |item| item["choices"]["options"].as_array_mut().unwrap().reverse(),
    ];
    for change in changes {
        let web = Web::new();
        let seen = worded(&web);
        change(web.keeper().items.get_mut("demo:ASK").unwrap());
        let now = web.keeper().items["demo:ASK"].clone();
        let request = answer(1, "demo:ASK", &["a"], "", 0);
        let question = json!({"title": now["title"], "description": now["description"],
            "choices": now["choices"]});
        let refused = json!({"saved": false, "changed": true,
            "reason": "the question has changed", "question": question});
        assert_eq!(web.send(&request.clone().showing(&seen)), (409, refused));
        assert_eq!(web.keeper().posts, 0);
        assert_eq!(web.send(&request.showing(&now)).0, 200);
        assert!(web.keeper().rows[0]["body"].get("shown").is_none());
    }
}

#[test]
fn the_question_is_compared_after_the_row_the_chain_and_the_state() {
    let web = Web::new();
    let seen = worded(&web);
    web.keeper().items.get_mut("demo:ASK").unwrap()["title"] = json!("Which one?");
    let stale = |id, options: &[&str], replaces| {
        web.send(&answer(id, "demo:ASK", options, "", replaces).showing(&seen))
    };
    // Before the options: an option the item does not have is not the reason.
    let (status, body) = stale(1, &["z"], 0);
    assert_eq!((status, &body["changed"]), (409, &json!(true)), "{body}");

    let (status, body) = stale(1, &["a"], 7);
    assert_eq!(
        (status, &body["reason"], body.get("changed")),
        (409, &json!("another value is in effect"), None),
        "{body}"
    );
    for (field, value, reason) in [
        ("state", json!("done"), "the item is closed"),
        (
            "waits_on_operator",
            json!(false),
            "the item does not wait for the owner",
        ),
        (
            "kind",
            json!("decision"),
            "a decision record takes no answer",
        ),
    ] {
        let before = web.keeper().items["demo:ASK"][field].clone();
        web.keeper().items.get_mut("demo:ASK").unwrap()[field] = value;
        let (status, body) = stale(1, &["a"], 0);
        assert_eq!((status, &body["reason"]), (422, &json!(reason)), "{body}");
        web.keeper().items.get_mut("demo:ASK").unwrap()[field] = before;
    }

    // A stored row is answered as before, whatever the repeat says it showed.
    assert_eq!(web.answer(2, "demo:ASK", &["a"], "", 0).0, 200);
    let (status, body) = stale(2, &["a"], 0);
    assert_eq!((status, &body["saved"]), (200, &json!(true)), "{body}");
    assert_eq!(web.keeper().posts, 1);
}

#[test]
fn shown_is_64_hex_digits() {
    let web = Web::new();
    for shown in [
        json!(""),
        json!("0".repeat(63)),
        json!("0".repeat(65)),
        json!("g".repeat(64)),
        json!("é".repeat(32)),
        json!(7),
        Value::Null,
    ] {
        let request = answer(1, "demo:ASK", &["a"], "", 0).field("shown", shown.clone());
        let (status, body) = web.send(&request);
        assert_eq!(status, 400, "{shown}: {body}");
    }
    assert_eq!(web.keeper().posts, 0);
}

#[test]
fn a_long_question_is_sent_back_whole() {
    let web = Web::new();
    let long = "Ä".repeat(60_000);
    web.keeper().items.get_mut("demo:ASK").unwrap()["description"] = json!(long);
    let (status, body) = web.send(&answer(1, "demo:ASK", &["a"], "", 0));
    assert_eq!(status, 409, "{}", body["reason"]);
    assert_eq!(
        body["question"]["description"].as_str(),
        Some(long.as_str())
    );
}
