//! A saved answer keeps the words of what was chosen, as the item had them when it was saved.
use super::support::{answer, uuid, Request, Web};
use serde_json::{json, Value};
use std::process::Command;

fn label(web: &Web, at: usize, words: &str) {
    web.keeper().items.get_mut("demo:ASK").unwrap()["choices"]["options"][at]["label"] =
        json!(words);
}

/// `plangraph owner answers` with the profile of the stub.
fn answers(web: &Web, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["owner", "answers"])
        .args(args)
        .env("HOME", web.dir.path())
        .env("PG_URL", web.url())
        .env("PG_TOKEN_FILE", web.dir.path().join("token"))
        .env_remove("PLANGRAPH_ENV_FILE")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_STATE_HOME")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn held(web: &Web) -> Value {
    web.state()["answers"]["demo:ASK"].clone()
}

#[test]
fn the_words_stay_when_the_option_is_renamed_and_renamed_back() {
    let web = Web::new();
    let (status, saved) = web.answer(1, "demo:ASK", &["b"], "", 0);
    assert_eq!(status, 200, "{saved}");
    let value = json!({"options": ["b"], "labels": ["B"], "text": ""});
    assert_eq!(saved["value"], value);
    assert_eq!(web.keeper().rows[0]["body"]["labels"], json!(["B"]));

    label(&web, 1, "Bright red");
    let now = held(&web);
    assert_eq!(
        (&now["labels"], &now["item_changed"]),
        (&json!(["B"]), &json!(true))
    );
    let json: Value = serde_json::from_str(&answers(&web, &["--json"])).unwrap();
    assert_eq!(json["answers"][0]["labels"], json!(["B"]), "{json}");
    let text = answers(&web, &[]);
    assert!(text.contains("  options: b\n  chosen b: B\n"), "{text}");

    label(&web, 1, "B");
    let now = held(&web);
    assert_eq!(
        (&now["labels"], &now["item_changed"]),
        (&json!(["B"]), &json!(false))
    );
}

#[test]
fn the_browser_sends_no_words() {
    let web = Web::new();
    let request = answer(1, "demo:ASK", &["a"], "", 0).field("labels", json!(["Yes, all of it"]));
    assert_eq!(web.send(&request).0, 400);
    assert_eq!(web.keeper().posts, 0);
}

#[test]
fn a_409_has_the_words_and_says_whether_the_item_changed() {
    let web = Web::new();
    assert_eq!(web.answer(1, "demo:ASK", &["a"], "", 0).0, 200);
    let value = json!({"options": ["a"], "labels": ["A"], "text": ""});
    let (status, body) = web.answer(2, "demo:ASK", &["b"], "", 0);
    assert_eq!(
        (status, &body["value"], &body["item_changed"]),
        (409, &value, &json!(false)),
        "{body}"
    );
    label(&web, 0, "Another");
    let (status, body) = web.answer(3, "demo:ASK", &["b"], "", 0);
    assert_eq!(
        (status, &body["value"], &body["item_changed"]),
        (409, &value, &json!(true)),
        "{body}"
    );
    // A repeat of a replaced answer is told of the one in effect, also when the item is gone.
    assert_eq!(web.answer(4, "demo:ASK", &["b"], "", 1).0, 200);
    let first = answer(1, "demo:ASK", &["a"], "", 0);
    web.keeper().items.clear();
    let (status, body) = web.send(&first);
    assert_eq!(
        (status, &body["value"]["labels"], &body["item_changed"]),
        (409, &json!(["B"]), &json!(true)),
        "{body}"
    );
}

#[test]
fn a_row_without_words_still_counts() {
    let web = Web::new();
    assert_eq!(web.answer(1, "demo:ASK", &["a"], "", 0).0, 200);
    web.keeper().rows[0]["body"]
        .as_object_mut()
        .unwrap()
        .remove("labels")
        .unwrap();
    let now = held(&web);
    assert_eq!(
        (&now["options"], &now["labels"]),
        (&json!(["a"]), &json!([]))
    );
    assert_eq!(web.answer(2, "demo:ASK", &["b"], "", 1).0, 200);
}

#[test]
fn nothing_chosen_stores_no_words_and_done_of_a_bare_task_is_done() {
    let web = Web::new();
    web.keeper().item("demo:TASK", "operator_task", Value::Null);
    assert_eq!(web.answer(1, "demo:ASK", &[], "in words", 0).0, 200);
    assert_eq!(web.answer(2, "demo:TASK", &["done"], "", 0).0, 200);
    let rows = web.keeper().rows.clone();
    assert!(rows[0]["body"].get("labels").is_none(), "{}", rows[0]);
    assert_eq!(rows[1]["body"]["labels"], json!(["Done"]));
}

#[test]
fn a_saved_reply_read_again_has_the_same_words() {
    let web = Web::new();
    let body = json!({"request_id": uuid(1), "key": "demo:ASK", "options": ["a"], "text": "",
        "replaces": 0, "shown": "0".repeat(64)});
    assert_eq!(web.answer(1, "demo:ASK", &["a"], "", 0).0, 200);
    label(&web, 0, "Later words");
    let (status, again) = web.send(&Request::post("/next/api/answer", &body));
    assert_eq!(
        (status, &again["value"]["labels"]),
        (200, &json!(["A"])),
        "{again}"
    );
}
