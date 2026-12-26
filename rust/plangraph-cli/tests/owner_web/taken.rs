//! What the page is told of the take of a saved row.
use super::support::{secret, Web};
use serde_json::{json, Value};

fn saved(web: &Web) -> i64 {
    let (status, reply) = web.answer(1, "demo:ASK", &["a"], "", 0);
    assert_eq!(status, 200, "{reply}");
    reply["seq"].as_i64().unwrap()
}

fn message(web: &Web) -> Value {
    web.state()["answers"]["demo:ASK"].clone()
}

fn confirm(web: &Web, seq: i64) {
    let mut keeper = web.keeper();
    let row = keeper.rows.iter_mut().find(|row| row["seq"] == seq);
    row.unwrap()["delivery"] = json!("confirmed");
}

/// Nothing here sends an answer to a session, so no reply may say when it will arrive or that it
/// has; the file of roles of such a delivery changes nothing.
#[test]
fn the_state_says_when_an_answer_was_taken_and_nothing_of_a_delivery() {
    let mut web = Web::new();
    let roles = "roles = [\"lead\"]\noverseer = \"lead\"\n";
    secret(&web.dir.path().join("fleet-roles.toml"), roles);
    web.socket = web.instance("roles", "[\"demo\"]", super::support::own_uid);
    web.keeper().items.get_mut("demo:ASK").unwrap()["description"] =
        json!("Decision parts:\nAsked by: lead");
    let seq = saved(&web);
    let answer = message(&web);
    assert_eq!(answer["to"], "demo-lead", "{answer}");
    assert_eq!(answer["taken_at"], Value::Null);
    for field in ["due", "delivery_known", "delivered_at", "untaken"] {
        assert!(answer.get(field).is_none(), "{field}: {answer}");
    }

    confirm(&web, seq);
    let ack = json!({"from": "demo-lead", "to": "bus-ack", "key": "",
        "trace_id": format!("ack:{seq}"), "ts": 1772360400000_i64, "body": {"ack": seq}});
    web.keeper().add_row("demo-lead", ack);
    let answer = message(&web);
    assert_eq!(answer["taken_at"], "2026-03-01T10:20:00Z", "{answer}");
    assert_eq!(answer["taken_known"], true);
}

#[test]
fn a_slow_lookup_of_the_take_leaves_the_state_and_says_it_is_not_known() {
    let web = Web::new();
    let seq = saved(&web);
    confirm(&web, seq);
    // Longer than the service has for a request.
    web.keeper().ack_delay = Some(std::time::Duration::from_secs(25));
    let state = web.state();
    let answer = &state["answers"]["demo:ASK"];
    assert_eq!(state["settings"], json!({}));
    assert!(state["editable_settings"].is_object());
    assert_eq!(answer["taken_known"], false, "{answer}");
    assert_eq!(answer["taken_at"], Value::Null);
    assert_eq!(answer["delivery"], "confirmed");
}

#[test]
fn a_slow_reading_of_the_order_comes_before_the_look_up_of_a_take() {
    let web = Web::new();
    let seq = saved(&web);
    confirm(&web, seq);
    {
        let mut keeper = web.keeper();
        // The look-up would take all the time there is, and the order needs more than is kept back.
        keeper.ack_delay = Some(std::time::Duration::from_secs(25));
        keeper.order_delay = Some(std::time::Duration::from_secs(2));
    }
    let state = web.state();
    assert_eq!(state["order"]["order"], json!(["demo", "tools"]), "{state}");
    assert_eq!(
        state["answers"]["demo:ASK"]["taken_known"], false,
        "{state}"
    );
}

#[test]
fn a_slow_reading_of_the_lift_lists_comes_before_the_look_up_of_a_take() {
    let web = Web::new();
    let seq = saved(&web);
    confirm(&web, seq);
    {
        let mut keeper = web.keeper();
        keeper.lists = Some(vec![
            json!({"key": "demo:ASK", "option": "a", "sha256": "0", "items": []}),
        ]);
        // The look-up would take all the time there is, and the lists need more than is kept back.
        keeper.ack_delay = Some(std::time::Duration::from_secs(25));
        keeper.lists_delay = Some(std::time::Duration::from_secs(2));
    }
    let state = web.state();
    assert_eq!(state["lists"]["demo:ASK"]["option"], "a", "{state}");
    assert_eq!(
        state["answers"]["demo:ASK"]["taken_known"], false,
        "{state}"
    );
}
