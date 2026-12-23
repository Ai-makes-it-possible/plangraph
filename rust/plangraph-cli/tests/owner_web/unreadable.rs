//! A row of the owner's channel that this program cannot read is never skipped without a word.
use super::support::{uuid, Request, Web};
use serde_json::{json, Value};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const SAID: &str = "written by a newer program, update this one";

/// `plangraph owner …` with the profile of the stub.
fn owner(web: &Web, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .arg("owner")
        .args(args)
        .env("HOME", web.dir.path())
        .env("PG_URL", web.url())
        .env("PG_TOKEN_FILE", web.dir.path().join("token"))
        .env_remove("PLANGRAPH_ENV_FILE")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_STATE_HOME")
        .output()
        .unwrap()
}

/// The command ended with an error and named the row; what it printed all the same.
fn named(web: &Web, args: &[&str], row: &str) -> String {
    let output = owner(web, args);
    assert!(!output.status.success(), "{args:?} {output:?}");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains(&format!("{row}: {SAID}")), "{args:?} {said}");
    String::from_utf8(output.stdout).unwrap()
}

fn listed(web: &Web, args: &[&str], row: &str) -> Value {
    serde_json::from_str(&named(web, args, row)).unwrap()
}

/// A later row of the service, made from its first one, with this change to its body.
fn later(web: &Web, replaces: i64, change: fn(&mut Value)) -> i64 {
    let mut keeper = web.keeper();
    let mut row = keeper.rows[0].clone();
    row["msg_id"] = json!(uuid(90 + keeper.rows.len() as u64));
    row["body"]["replaces"] = json!(replaces);
    change(&mut row["body"]);
    keeper.add_row("owner-web", row)
}

fn unknown_field(body: &mut Value) {
    body["mood"] = json!("new");
}

fn answered() -> Web {
    let web = Web::new();
    assert_eq!(web.answer(1, "demo:ASK", &["a"], "", 0).0, 200);
    web
}

#[test]
fn a_row_no_program_knows_is_named_and_hides_the_older_answer() {
    let web = answered();
    assert_eq!(later(&web, 1, unknown_field), 2);
    let state = web.state();
    assert!(state["answers"]["demo:ASK"].is_null(), "{state}");
    assert_eq!(state["unreadable"], json!([{"key": "demo:ASK", "seq": 2}]));

    assert_eq!(named(&web, &["answers"], "#2 demo:ASK"), "");
    named(&web, &["answers", "--since", "5"], "#2 demo:ASK");
    let found = listed(&web, &["answers", "--json"], "#2 demo:ASK");
    let row = json!([{"seq": 2, "key": "demo:ASK"}]);
    assert_eq!(found, json!({"answers": [], "unreadable": row}));

    // Neither it nor the answer it replaced is taken.
    assert_eq!(named(&web, &["answers", "--take", "2"], "#2 demo:ASK"), "");
    let output = owner(&web, &["answers", "--take", "1"]);
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && output.stdout.is_empty(),
        "{output:?}"
    );
    assert!(said.contains(&format!("#2 demo:ASK: {SAID}")), "{said}");
    assert!(!said.contains("take that one"), "{said}");
}

#[test]
fn another_version_and_another_form_are_named_too() {
    let changes: [fn(&mut Value); 5] = [
        |body| body["v"] = json!(2),
        |body| *body = json!("{not json"),
        |body| {
            body.as_object_mut().unwrap().remove("epoch");
        },
        |body| body["source"] = json!("cli"),
        |body| body["kind"] = json!("order"),
    ];
    for change in changes {
        let web = answered();
        later(&web, 1, change);
        let state = web.state();
        assert!(state["answers"]["demo:ASK"].is_null(), "{state}");
        assert_eq!(state["unreadable"][0]["seq"], 2, "{state}");
        named(&web, &["answers"], "#2 demo:ASK");
    }
}

#[test]
fn a_write_that_names_its_number_replaces_it() {
    let web = answered();
    later(&web, 1, unknown_field);
    let (status, body) = web.answer(2, "demo:ASK", &["b"], "", 1);
    assert_eq!(
        (status, &body["value"], &body["seq"], &body["unreadable"]),
        (409, &Value::Null, &json!(2), &json!(true)),
        "{body}"
    );
    assert_eq!(web.answer(3, "demo:ASK", &["b"], "", 2).0, 200);
    let state = web.state();
    assert_eq!(state["answers"]["demo:ASK"]["seq"], 3, "{state}");
    assert!(state.get("unreadable").is_none(), "{state}");
    // The row that was replaced is still named, also by the take of its successor.
    let found = listed(&web, &["answers", "--json"], "#2 demo:ASK");
    assert_eq!(found["answers"][0]["seq"], 3, "{found}");
    let taken = listed(&web, &["answers", "--take", "3", "--json"], "#2 demo:ASK");
    assert_eq!(taken["answers"][0]["seq"], 3, "{taken}");
}

#[test]
fn a_row_that_replaced_nothing_is_named_and_changes_nothing() {
    let web = answered();
    later(&web, 0, unknown_field);
    let state = web.state();
    assert_eq!(state["answers"]["demo:ASK"]["seq"], 1, "{state}");
    assert!(state.get("unreadable").is_none(), "{state}");
    let found = listed(&web, &["answers", "--json"], "#2 demo:ASK");
    assert_eq!(found["answers"][0]["seq"], 1, "{found}");
}

#[test]
fn a_row_of_another_item_does_not_hinder_a_take() {
    let web = answered();
    web.keeper()
        .item("demo:TWO", "question", super::stub::two_choices());
    assert_eq!(web.answer(2, "demo:TWO", &["a"], "", 0).0, 200);
    let mut row = web.keeper().rows[1].clone();
    row["body"]["replaces"] = json!(2);
    row["body"]["mood"] = json!("new");
    row["msg_id"] = json!(uuid(99));
    web.keeper().add_row("owner-web", row);
    let output = owner(&web, &["answers", "--take", "1"]);
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn an_order_that_cannot_be_read_is_not_answered_by_an_older_one() {
    let web = Web::new();
    let order = |id, order: &[&str], replaces: i64| {
        let body = json!({"request_id": uuid(id), "order": order, "replaces": replaces});
        web.send(&Request::post("/next/api/order", &body))
    };
    assert_eq!(order(1, &["tools", "demo"], 0).0, 200);
    later(&web, 1, unknown_field);
    let state = web.state();
    let start = json!({"order": ["demo", "tools"], "login": null, "at": null, "seq": 2,
        "unreadable": true});
    assert_eq!(
        (&state["order"], &state["can_undo"]),
        (&start, &json!(false))
    );
    let found = listed(&web, &["order", "--json"], "#2 order");
    assert_eq!(
        (&found["order"], &found["seq"], &found["unreadable"]),
        (&Value::Null, &json!(2), &json!([{"seq": 2, "key": ""}])),
        "{found}"
    );
    let text = named(&web, &["order"], "#2 order");
    assert_eq!(text, "the order in effect cannot be read\n");
    assert_eq!(order(2, &["demo"], 2).0, 200);
    assert_eq!(web.state()["order"]["order"], json!(["demo"]));
}

#[test]
fn a_slow_keeper_does_not_delay_the_409() {
    let web = answered();
    web.keeper().snapshot_delay = Some(Duration::from_secs(6));
    let began = Instant::now();
    let (status, body) = web.answer(2, "demo:ASK", &["b"], "", 0);
    assert!(began.elapsed() < Duration::from_secs(4), "{body}");
    assert_eq!(
        (status, &body["value"]["options"]),
        (409, &json!(["a"])),
        "{body}"
    );
    assert!(body.get("item_changed").is_none(), "{body}");
}

#[test]
fn the_question_whether_it_changed_leaves_time_for_the_409() {
    let web = answered();
    {
        let mut keeper = web.keeper();
        // Of the 15 seconds 14 are for the keeper; this read leaves less than the reserve.
        keeper.show_delay = Some(Duration::from_millis(13_200));
        keeper.snapshot_delay = Some(Duration::from_secs(6));
    }
    let (status, body) = web.answer(2, "demo:ASK", &["b"], "", 0);
    assert_eq!(
        (status, &body["value"]["options"]),
        (409, &json!(["a"])),
        "{body}"
    );
    assert!(body.get("item_changed").is_none(), "{body}");
    assert_eq!(web.keeper().snapshots, 0);
}

#[test]
fn words_that_do_not_fit_are_left_out_and_the_answer_is_saved() {
    let web = Web::new();
    let ids = ["o0", "o1", "o2", "o3", "o4", "o5"];
    // A letter outside the basic plane counts 12 bytes for the keeper.
    let label = "\u{1d538}".repeat(60);
    let options = ids.map(|id| json!({"id": id, "label": label}));
    let choices = json!({"options": options, "multiple": true});
    web.keeper().item("demo:MANY", "question", choices);
    let (status, saved) = web.answer(1, "demo:MANY", &ids, "", 0);
    assert_eq!(status, 200, "{saved}");
    assert_eq!(saved["value"]["labels"], json!([]), "{saved}");
    let row = web.keeper().rows[0].clone();
    assert!(row["body"].get("labels").is_none(), "{row}");
    assert_eq!(web.state()["answers"]["demo:MANY"]["options"], json!(ids));
}
