//! WEB-QUESTIONS-MORE-OPTIONS: six options at once, and the two ways out that are no answer.
use super::stub::TOKEN;
use super::support::{secret, Request, Web};
use serde_json::{json, Value};
use std::process::Command;

const KEY: &str = "demo:ASK";

fn uuid(n: u64) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

fn shown(web: &Web) -> String {
    let item = web.keeper().find(KEY).cloned().unwrap();
    plangraph_cli::owner_web::question_digest(&item)
}

fn post(web: &Web, path: &str, body: Value) -> (u16, Value) {
    web.send(&Request::post(&format!("/next/api/{path}"), &body))
}

fn later(web: &Web, n: u64, day: &str, replaces: i64) -> (u16, Value) {
    let body = json!({"request_id": uuid(n), "key": KEY, "day": day, "replaces": replaces});
    post(web, "later", body)
}

fn more(web: &Web, n: u64, text: &str, replaces: i64) -> (u16, Value) {
    let body = json!({"request_id": uuid(n), "key": KEY, "text": text, "replaces": replaces,
        "shown": shown(web)});
    post(web, "more", body)
}

/// `plangraph owner …` against the stub: the exit code and what it printed.
fn command(web: &Web, args: &[&str]) -> (i32, String) {
    let token = web.dir.path().join("reader");
    secret(&token, TOKEN);
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .arg("owner")
        .args(args)
        .env_clear()
        .env("HOME", web.dir.path())
        .env("PG_URL", web.url())
        .env("PG_TOKEN_FILE", token)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    (output.status.code().unwrap(), said)
}

#[test]
fn six_long_options_are_taken_at_once() {
    let web = Web::new();
    let ids: Vec<String> = (1..=6).map(|n| format!("way-{n}")).collect();
    let options: Vec<Value> = ids
        .iter()
        .map(|id| json!({"id": id, "label": format!("{id}: {}", "a long way of saying it ".repeat(6))}))
        .collect();
    {
        let mut keeper = web.keeper();
        let item = keeper.items.get_mut(KEY).unwrap();
        item["choices"] = json!({"options": options});
        item["description"] = json!("Decision parts:\nSeveral answers: yes");
    }
    let chosen: Vec<&str> = ids.iter().map(String::as_str).collect();
    let (status, reply) = web.answer(1, KEY, &chosen, "", 0);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["value"]["options"], json!(ids));
    assert_eq!(reply["value"]["labels"].as_array().unwrap().len(), 6);
    assert_eq!(web.state()["answers"][KEY]["options"], json!(ids));
}

#[test]
fn a_reminder_is_no_answer_and_can_be_taken_back() {
    let web = Web::new();
    for bad in ["2030-02-30", "tomorrow", "2030-1-5", "+2030-01-05"] {
        let (status, reply) = later(&web, 1, bad, 0);
        assert_eq!(status, 422, "{bad}: {reply}");
    }
    let (status, reply) = later(&web, 2, "2030-01-05", 0);
    assert_eq!(status, 200, "{reply}");
    let seq = reply["seq"].as_i64().unwrap();
    assert_eq!(reply["value"]["day"], "2030-01-05");
    let state = web.state();
    assert_eq!(state["later"][KEY]["day"], "2030-01-05", "{state}");
    assert_eq!(state["answers"], json!({}));
    assert_eq!(
        later(&web, 3, "2030-01-06", 0).0,
        409,
        "another one is in effect"
    );
    let (status, reply) = later(&web, 4, "", seq);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(web.state()["later"][KEY]["day"], "");
    assert_eq!(web.keeper().rows[0]["trace_id"], "owner-later");
}

#[test]
fn a_request_for_information_is_no_answer_and_says_when_the_text_changed() {
    let web = Web::new();
    assert_eq!(more(&web, 1, " \n", 0).0, 422);
    let stale = json!({"request_id": uuid(2), "key": KEY, "text": "Which?", "replaces": 0,
        "shown": "0".repeat(64)});
    let (status, reply) = post(&web, "more", stale);
    assert_eq!((status, &reply["changed"]), (409, &json!(true)), "{reply}");
    let (status, reply) = more(&web, 3, "Which colour of the two?", 0);
    assert_eq!(status, 200, "{reply}");
    let state = web.state();
    let asked = &state["asked"][KEY];
    assert_eq!(asked["text"], "Which colour of the two?", "{state}");
    assert_eq!(
        (&asked["to"], &asked["item_changed"]),
        (&json!("demo-lead"), &json!(false))
    );
    assert_eq!(state["answers"], json!({}));
    // A claim moves the epoch and leaves the text as it was.
    web.keeper().items.get_mut(KEY).unwrap()["epoch"] = json!(2);
    assert_eq!(web.state()["asked"][KEY]["item_changed"], false);
    web.keeper().items.get_mut(KEY).unwrap()["title"] = json!("Said better");
    assert_eq!(web.state()["asked"][KEY]["item_changed"], true);
}

/// What `owner answers` lists with `args`, read as JSON.
fn listed(web: &Web, args: &[&str]) -> Value {
    let all = [&["answers", "--json"], args].concat();
    let (code, said) = command(web, &all);
    assert_eq!(code, 0, "{said}");
    serde_json::from_str(&said).unwrap()
}

#[test]
fn the_commands_of_answers_list_an_open_request_apart_and_no_reminder() {
    let web = Web::new();
    assert_eq!(later(&web, 1, "2030-01-05", 0).0, 200);
    let (_, reply) = more(&web, 2, "What does it cost?", 0);
    let seq = reply["seq"].as_i64().unwrap();
    // A list of its own: who reads `answers` meets no request there.
    let all = listed(&web, &[]);
    assert_eq!(all["answers"], json!([]), "{all}");
    let requests = all["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 1, "{all}");
    assert_eq!(
        (
            &requests[0]["seq"],
            &requests[0]["key"],
            &requests[0]["text"]
        ),
        (&json!(seq), &json!(KEY), &json!("What does it cost?"))
    );
    assert_eq!(listed(&web, &["--key", KEY]), all);
    let none = json!({"answers": []});
    assert_eq!(listed(&web, &["--key", "demo:OTHER"]), none);
    assert_eq!(listed(&web, &["--since", &seq.to_string()]), none);
    let (code, said) = command(&web, &["answers"]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains(&format!("#{seq} {KEY} by ")), "{said}");
    assert!(said.contains("asks for more information"), "{said}");
    assert!(said.contains("What does it cost?"), "{said}");
    let (code, said) = command(&web, &["answers", "--take", &seq.to_string()]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("What does it cost?"), "{said}");
    assert_eq!(
        web.keeper().acks,
        [json!(seq)],
        "--take acknowledges the request"
    );
    // The stub only notes an acknowledgement; the keeper then says the row is confirmed.
    web.keeper().rows.last_mut().unwrap()["delivery"] = json!("confirmed");
    assert_eq!(listed(&web, &[]), none);
    assert_eq!(command(&web, &["answers"]), (0, String::new()));
}

#[test]
fn a_request_taken_back_is_not_listed_and_one_that_cannot_be_read_is_named() {
    let web = Web::new();
    let (_, reply) = more(&web, 1, "Which of the two?", 0);
    let first = reply["seq"].as_i64().unwrap();
    assert_eq!(more(&web, 2, "", first).0, 200);
    assert_eq!(listed(&web, &[]), json!({"answers": []}));
    let mut newer = web.keeper().rows[0].clone();
    newer["body"]["added_later"] = json!(true);
    let seq = web.keeper().add_row("owner-web", newer);
    let (code, said) = command(&web, &["answers"]);
    assert_ne!(code, 0, "{said}");
    assert!(
        said.contains(&format!("#{seq} {KEY}: written by a newer program")),
        "{said}"
    );
    // In the JSON list nothing else tells a request from an answer.
    let (code, said) = command(&web, &["answers", "--json"]);
    assert_ne!(code, 0, "{said}");
    let listed: Value = serde_json::from_str(said.lines().next().unwrap()).unwrap();
    assert_eq!(
        listed["unreadable"],
        json!([{"seq": seq, "key": KEY, "request": true}])
    );
}

#[test]
fn a_closed_item_takes_neither() {
    let web = Web::new();
    web.keeper().items.get_mut(KEY).unwrap()["state"] = json!("done");
    assert_eq!(later(&web, 1, "2030-01-05", 0).0, 422);
    assert_eq!(more(&web, 2, "Why?", 0).0, 422);
}

#[test]
fn the_words_of_a_request_stand_where_no_script_reads_the_text_of_a_row() {
    let web = Web::new();
    assert_eq!(more(&web, 1, "Which of the two?", 0).0, 200);
    let body = web.keeper().rows[0]["body"].clone();
    assert_eq!(body["words"], "Which of the two?");
    assert!(body.get("text").is_none(), "{body}");
}

#[test]
fn a_request_can_be_taken_back() {
    let web = Web::new();
    assert_eq!(more(&web, 1, "", 0).0, 422, "nothing to take back");
    let asked = |web: &Web| web.state()["asked"][KEY].clone();
    let (_, reply) = more(&web, 2, "Which of the two?", 0);
    let first = reply["seq"].as_i64().unwrap();
    let (status, reply) = more(&web, 3, "", first);
    assert_eq!(status, 200, "{reply}");
    let second = reply["seq"].as_i64().unwrap();
    assert_eq!(asked(&web), json!({"seq": second, "withdrawn": true}));
    assert_eq!(more(&web, 4, "", second).0, 422, "taken back already");
    let (code, said) = command(&web, &["answers", "--take", &second.to_string()]);
    assert_eq!(code, 2, "{said}");
    assert!(said.contains("back"), "{said}");
    let (code, said) = command(&web, &["answers", "--take", &first.to_string()]);
    assert_eq!(code, 2, "{said}");
    assert!(said.contains(&format!("replaced by {second}")), "{said}");
    let taken_back = format!("#{second} {KEY} takes the request back");
    assert!(said.contains(&taken_back), "{said}");
}

#[test]
fn the_take_of_a_request_names_an_unreadable_row_of_its_item_and_fails() {
    let web = Web::new();
    let (_, reply) = more(&web, 1, "Which of the two?", 0);
    let seq = reply["seq"].as_i64().unwrap();
    // It replaced nothing, so the request stays in effect beside it.
    let mut newer = web.keeper().rows[0].clone();
    newer["msg_id"] = json!(uuid(90));
    newer["body"]["replaces"] = json!(0);
    newer["body"]["added_later"] = json!(true);
    let unread = web.keeper().add_row("owner-web", newer);
    let (code, said) = command(&web, &["answers", "--json", "--take", &seq.to_string()]);
    assert_eq!(code, 2, "{said}");
    let named = format!("#{unread} {KEY}: written by a newer program");
    assert!(said.contains(&named), "{said}");
    let taken: Value = serde_json::from_str(said.lines().next().unwrap()).unwrap();
    assert_eq!(taken["requests"][0]["seq"], seq, "{taken}");
    assert_eq!(
        taken["unreadable"],
        json!([{"seq": unread, "key": KEY, "request": true}])
    );
    assert_eq!(web.keeper().acks, [json!(seq)], "the request is taken");
}
