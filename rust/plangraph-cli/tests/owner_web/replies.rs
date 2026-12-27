//! `replies.json` holds one reply of each kind, with markers for verified or variable data.
use super::support::{answer, uuid, Fault, Request, Web};
use plangraph_cli::owner_web::editable_settings;
use serde_json::{json, Map, Value};

const TABLE: &str = include_str!("replies.json");

/// The time of a save is all that differs between runs.
fn timeless(value: &mut Value) {
    if let Value::Object(fields) = value {
        for (name, field) in fields {
            if name == "at" && field.is_string() {
                *field = json!("<at>");
            }
            timeless(field);
        }
    }
}

fn order(id: u64, order: &[&str], replaces: i64) -> Request {
    let body = json!({"request_id": uuid(id), "order": order, "replaces": replaces});
    Request::post("/next/api/order", &body)
}

fn undo(id: u64, replaces: i64) -> Request {
    let body = json!({"request_id": uuid(id), "replaces": replaces});
    Request::post("/next/api/undo", &body)
}

#[test]
/// Check the live reply table and its owner-only settings catalogue.
fn the_page_tests_play_back_what_the_service_sends() {
    let web = Web::new();
    let mut seen = Map::new();
    let catalogue = editable_settings();
    let mut take = |name: &str, request: &Request| {
        let (status, mut body) = web.send(request);
        let settings = body.get_mut("editable_settings");
        if matches!(name, "state_empty" | "state_saved" | "state_unreadable") {
            let settings = settings.expect(name);
            assert_eq!(*settings, catalogue, "{name}");
            *settings = json!("<editable>");
        } else {
            assert!(settings.is_none(), "{name} included editable settings");
        }
        timeless(&mut body);
        seen.insert(name.into(), json!({"status": status, "body": body}));
    };
    let state = Request::get("/next/api/state");
    let visitor = |request: Request| request.with("Remote-User", "visitor");
    take("state_empty", &state);
    take("state_guest", &visitor(state.clone()));
    take(
        "not_allowed",
        &visitor(answer(1, "demo:ASK", &["a"], "", 0)),
    );
    let profile = Request::post("/next/api/profile", &json!({}));
    take("profile_not_ready", &profile.without("Plangraph-Login"));
    take(
        "bad_request",
        &order(1, &["demo"], 0).field("more", json!(1)),
    );
    take("nothing_to_undo", &undo(2, 0));
    take("conflict_none", &answer(3, "demo:ASK", &["a"], "", 5));
    take(
        "changed",
        &answer(4, "demo:ASK", &["a"], "", 0).field("shown", json!("0".repeat(64))),
    );
    take("refused_item", &answer(5, "demo:ASK", &["c"], "", 0));
    web.keeper().fault = Some(Fault::Refuse);
    take("keeper_refused", &answer(6, "demo:ASK", &["a"], "", 0));
    take("saved_answer", &answer(7, "demo:ASK", &["a"], "", 0));
    take("used", &answer(7, "demo:ASK", &["b"], "", 0));
    take("conflict_answer", &answer(8, "demo:ASK", &["b"], "", 0));
    take("saved_order", &order(9, &["tools", "demo"], 0));
    take("conflict_order", &order(10, &["demo"], 0));
    take("state_saved", &state);
    take("undone", &undo(11, 2));
    web.keeper().fault = Some(Fault::DropAfterStore);
    take("unknown", &order(12, &["demo"], 3));
    // A row in place of the answer that this service cannot read.
    {
        let mut keeper = web.keeper();
        let mut row = keeper.rows[0].clone();
        row["msg_id"] = json!(uuid(99));
        row["body"]["replaces"] = json!(1);
        row["body"]["mood"] = json!("new");
        keeper.add_row("owner-web", row);
    }
    take("state_unreadable", &state);
    take(
        "conflict_unreadable",
        &answer(13, "demo:ASK", &["b"], "", 1),
    );
    let mut table: Value = serde_json::from_str(TABLE).unwrap();
    // The last entry is no reply; the next test reads it.
    table.as_object_mut().unwrap().remove("item_changed");
    assert_eq!(Value::Object(seen), table);
}

#[test]
fn item_changed_follows_the_cases_that_the_page_stub_follows() {
    let table: Value = serde_json::from_str(TABLE).unwrap();
    let item = &table["item_changed"]["item"];
    for case in table["item_changed"]["cases"].as_array().unwrap() {
        let web = Web::new();
        web.keeper().items.insert("demo:ASK".into(), item.clone());
        assert_eq!(web.answer(1, "demo:ASK", &["a"], "", 0).0, 200);
        {
            let mut keeper = web.keeper();
            match case["change"].as_object() {
                Some(fields) => {
                    let held = keeper.items.get_mut("demo:ASK").unwrap();
                    for (name, value) in fields {
                        held[name] = value.clone();
                    }
                }
                None => keeper.items.clear(),
            }
        }
        let said = &web.state()["answers"]["demo:ASK"]["item_changed"];
        assert_eq!(said, &case["item_changed"], "{}", case["case"]);
    }
}
