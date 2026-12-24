//! What the read commands say.
use super::stub::Keeper;
use super::support::{uuid, Web};
use serde_json::{json, Value};
use std::process::{Command, Output};

fn take(web: &Web, seq: i64) -> Output {
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["owner", "answers", "--take", &seq.to_string(), "--json"])
        .env("HOME", web.dir.path())
        .env("PG_URL", web.url())
        .env("PG_TOKEN_FILE", web.dir.path().join("token"))
        .env_remove("PLANGRAPH_ENV_FILE")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_STATE_HOME")
        .output()
        .unwrap()
}

#[test]
fn take_of_a_replaced_answer_names_the_one_in_effect() {
    let web = Web::new();
    for (id, option, replaces) in [(1, "a", 0), (2, "b", 1), (3, "a", 2)] {
        assert_eq!(web.answer(id, "demo:ASK", &[option], "", replaces).0, 200);
    }
    // A row that never took effect was not replaced.
    let late = web.keeper().rows[1].clone();
    let late = web.keeper().add_row("owner-web", late);
    for (seq, message) in [
        (1, "message 1 was replaced by 3; take that one".to_owned()),
        (2, "message 2 was replaced by 3; take that one".to_owned()),
        (late, format!("message {late} is not an answer in effect")),
        (99, "message 99 is not an answer in effect".to_owned()),
    ] {
        let output = take(&web, seq);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(said.contains(&message), "{said}");
        // A replaced number is answered with the row in force.
        let shown = said.contains("#3 demo:ASK") && said.contains("options: a");
        assert_eq!(shown, seq < 3, "{said}");
    }
}

#[test]
fn take_of_a_taken_answer_says_so_shows_it_and_acknowledges_nothing() {
    let web = Web::new();
    assert_eq!(web.answer(1, "demo:ASK", &["a"], "", 0).0, 200);
    web.keeper().rows[0]["delivery"] = json!("confirmed");
    let output = take(&web, 1);
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("message 1 is taken already"), "{said}");
    let taken: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        (&taken["answers"][0]["seq"], web.keeper().acks.len()),
        (&json!(1), 0)
    );
}

#[test]
fn take_offers_no_row_that_came_after_the_rows_it_read() {
    let web = Web::new();
    assert_eq!(web.answer(1, "demo:ASK", &["a"], "", 0).0, 200);
    assert_eq!(web.answer(2, "demo:ASK", &["b"], "", 1).0, 200);
    // A newer program replaces answer 2 right after the command has read the rows.
    web.keeper().after_rows = Some(|keeper| {
        let mut row = keeper.rows[1].clone();
        row["msg_id"] = json!(uuid(99));
        row["body"]["replaces"] = json!(2);
        row["body"]["mood"] = json!("new");
        keeper.add_row("owner-web", row);
    });
    let output = take(&web, 1);
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(
        said.contains("message 1 was replaced by 2; take that one"),
        "{said}"
    );
}

/// `item_changed` of answer 1 as the page state and `answers --take` report it.
fn reported(web: &Web) -> (Value, Value) {
    let output = take(web, 1);
    assert!(output.status.success(), "{output:?}");
    let taken: Value = serde_json::from_slice(&output.stdout).unwrap();
    let state = web.state()["answers"]["demo:ASK"]["item_changed"].clone();
    (state, taken["answers"][0]["item_changed"].clone())
}

#[test]
fn wording_edited_between_the_read_and_the_write_is_a_changed_item() {
    let edits: [fn(&mut Keeper); 2] = [
        |keeper| keeper.items.get_mut("demo:ASK").unwrap()["title"] = json!("Another"),
        |keeper| keeper.items.get_mut("demo:ASK").unwrap()["description"] = json!("Another"),
    ];
    for edit in edits {
        let web = Web::new();
        web.keeper().after_read = Some(edit);
        assert_eq!(web.answer(1, "demo:ASK", &["a"], "", 0).0, 200);
        assert_eq!(reported(&web), (json!(true), json!(true)));
    }
}

#[test]
fn a_changed_several_answers_line_is_a_changed_item() {
    let web = Web::new();
    let several = |value: &str| {
        web.keeper().items.get_mut("demo:ASK").unwrap()["description"] =
            json!(format!("Decision parts:\nSeveral answers: {value}"));
    };
    several("yes");
    assert_eq!(web.answer(1, "demo:ASK", &["a", "b"], "", 0).0, 200);
    assert_eq!(reported(&web), (json!(false), json!(false)));
    several("no");
    assert_eq!(reported(&web), (json!(true), json!(true)));
}
