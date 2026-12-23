//! What is saved, what is refused and which saved row counts.
use super::support::{answer, uuid, Fault, Request, Web};
use serde_json::{json, Value};

/// The number of characters the service names in a refusal for a too long text.
fn surplus(reply: &(u16, Value)) -> usize {
    let reason = reply.1["reason"].as_str().unwrap();
    assert_eq!(reply.0, 422, "{reason}");
    reason
        .split(' ')
        .find_map(|word| word.parse().ok())
        .unwrap_or_else(|| panic!("no number in: {reason}"))
}

#[test]
fn answer_checks_the_item() {
    let web = Web::new();
    {
        let mut keeper = web.keeper();
        let options = json!([{"id": "a", "label": "A"}, {"id": "b", "label": "B"}]);
        keeper.item(
            "demo:MULTI",
            "question",
            json!({"options": options, "multiple": true}),
        );
        keeper.item("demo:TASK", "operator_task", Value::Null);
        keeper.item("demo:DEC", "decision", json!({"options": options}));
        for (key, field, value) in [
            ("demo:SHUT", "state", json!("done")),
            ("demo:GONE", "state", json!("cancelled")),
            ("demo:LANE", "waits_on_operator", json!(false)),
        ] {
            keeper.item(key, "lane", Value::Null);
            keeper.items.get_mut(key).unwrap()[field] = value;
        }
        keeper.aliases.insert("demo:OLD".into(), "demo:ASK".into());
    }
    for (key, options) in [
        ("demo:ASK", &["c"] as &[&str]),
        ("demo:ASK", &["a", "a"]),
        ("demo:MULTI", &["a", "a"]),
        ("demo:ASK", &["a", "b"]),
        ("demo:ASK", &["done"]),
        ("demo:MULTI", &["done", "a"]),
        ("demo:TASK", &["done", "a"]),
        ("demo:TASK", &["a"]),
        ("demo:SHUT", &[]),
        ("demo:GONE", &[]),
        ("demo:LANE", &[]),
        ("demo:DEC", &["a"]),
        ("demo:ASK", &[]),
    ] {
        let text = if options.is_empty() && key != "demo:ASK" {
            "text"
        } else {
            " \n "
        };
        let (status, body) = web.answer(1, key, options, text, 0);
        assert_eq!(status, 422, "{key} {options:?}: {body}");
        assert_eq!(body["saved"], false);
    }
    assert_eq!(web.answer(1, "demo:NONE", &[], "text", 0).0, 502);
    assert_eq!(web.answer(1, "", &[], "text", 0).0, 422);

    for filler in ["x", "é"] {
        let long = filler.repeat(2100);
        let over = surplus(&web.answer(2, "demo:ASK", &[], &long, 0));
        assert_eq!(web.keeper().posts, 0);
        let fits: String = long.chars().take(2100 - over).collect();
        let longer: String = long.chars().take(2101 - over).collect();
        assert_eq!(
            surplus(&web.answer(2, "demo:ASK", &[], &longer, 0)),
            1,
            "{filler}"
        );
        let other = Web::new();
        assert_eq!(
            other.answer(2, "demo:ASK", &[], &fits, 0).0,
            200,
            "{filler}"
        );
        assert_eq!(
            other.keeper().rows[0]["body"]["text"],
            fits.as_str(),
            "nothing was cut"
        );
    }

    assert_eq!(web.answer(3, "demo:MULTI", &["a", "b"], "", 0).0, 200);
    assert_eq!(web.answer(4, "demo:TASK", &["done"], "", 0).0, 200);
    let (status, body) = web.answer(5, "demo:OLD", &["a"], "", 0);
    assert_eq!(status, 200, "{body}");
    let state = web.state();
    assert_eq!(state["answers"]["demo:ASK"]["options"], json!(["a"]));
    assert!(state["answers"].get("demo:OLD").is_none());
    assert_eq!(state["answers"]["demo:ASK"]["item_changed"], false);

    web.keeper().items.get_mut("demo:ASK").unwrap()["choices"]["options"][0]["label"] =
        json!("New");
    assert_eq!(web.state()["answers"]["demo:ASK"]["item_changed"], true);
    web.keeper().items.get_mut("demo:TASK").unwrap()["epoch"] = json!(2);
    assert_eq!(web.state()["answers"]["demo:TASK"]["item_changed"], true);
    assert_eq!(web.state()["answers"]["demo:MULTI"]["item_changed"], false);
}

#[test]
fn unknown_outcome_is_resolved() {
    let web = Web::new();
    web.keeper().fault = Some(Fault::DropAfterStore);
    assert_eq!(
        web.answer(1, "demo:ASK", &["a"], "", 0),
        (504, json!({"saved": false, "unknown": true}))
    );
    let (status, body) = web.answer(1, "demo:ASK", &["a"], "", 0);
    assert_eq!(
        (status, &body["saved"], &body["seq"]),
        (200, &json!(true), &json!(1)),
        "{body}"
    );
    assert_eq!(web.keeper().posts, 1, "the repeat wrote nothing");

    for other in [
        answer(1, "demo:ASK", &["b"], "", 0),
        answer(1, "demo:ASK", &["a"], "more", 0),
        answer(1, "demo:ASK", &["a"], "", 1),
    ] {
        let (status, body) = web.send(&other);
        assert_eq!(
            (status, &body["reason"]),
            (409, &json!("request_id was used for something else"))
        );
    }

    // An older answer does not go over a newer one.
    assert_eq!(web.answer(2, "demo:ASK", &["b"], "", 1).0, 200);
    for stale in [0, 1, 7] {
        let (status, body) = web.answer(3, "demo:ASK", &["a"], "", stale);
        assert_eq!(
            (status, &body["saved"], &body["seq"]),
            (409, &json!(false), &json!(2)),
            "{body}"
        );
        assert_eq!(
            body["value"],
            json!({"options": ["b"], "labels": ["B"], "text": ""})
        );
        assert_eq!(body["login"], "owner");
    }
    assert_eq!(
        web.answer(1, "demo:ASK", &["a"], "", 0).0,
        409,
        "a replaced write stays replaced"
    );
    assert_eq!(web.keeper().posts, 2);

    // A write that arrives after its time limit, and after a newer one, changes nothing.
    web.keeper().fault = Some(Fault::Park);
    assert_eq!(web.answer(4, "demo:ASK", &["a"], "late", 2).0, 504);
    assert_eq!(web.answer(5, "demo:ASK", &["a"], "newer", 2).0, 200);
    web.keeper().deliver_parked();
    assert_eq!(web.state()["answers"]["demo:ASK"]["text"], "newer");
    let restarted = web.instance("restarted", "[\"demo\"]", super::support::own_uid);
    let (_, state) = super::support::send(&restarted, &Request::get("/next/api/state")).unwrap();
    assert_eq!(state["answers"]["demo:ASK"]["text"], "newer");
    let (status, body) = web.answer(4, "demo:ASK", &["a"], "late", 2);
    assert_eq!(
        (status, &body["value"]["text"]),
        (409, &json!("newer")),
        "{body}"
    );
}

#[test]
fn foreign_rows_do_not_count() {
    let web = Web::new();
    assert_eq!(web.answer(1, "demo:ASK", &["a"], "mine", 0).0, 200);
    let mine = web.keeper().rows[0].clone();
    let mut forged = mine.clone();
    forged["msg_id"] = json!(uuid(9));
    forged["body"]["replaces"] = json!(1);
    forged["body"]["text"] = json!("forged");
    let change = |field: &str, value: Value| {
        let mut row = forged.clone();
        row["body"][field] = value;
        row
    };
    let mut short = forged.clone();
    short["body"].as_object_mut().unwrap().remove("epoch");
    let signed = json!({"from": "worker-a", "to": "demo-lead", "trace_id": "owner-answer",
        "key": "demo:ASK", "body": {"text": forged["body"].to_string()}});
    let mut host = forged.clone();
    host["from"] = json!("worker-a");
    {
        let mut keeper = web.keeper();
        // A router may name a registered host as sender, even one called like the service.
        keeper.add_row("router", forged.clone());
        keeper.add_row("worker-a", host.clone());
        keeper.add_row("owner-web", host);
        keeper.add_row("worker-a", signed);
        keeper.add_row("owner-web", short);
        keeper.add_row("owner-web", change("extra", json!(true)));
        keeper.add_row("owner-web", change("v", json!(2)));
        keeper.add_row("owner-web", change("kind", json!("order")));
        keeper.add_row("owner-web", change("source", json!("cli")));
    }
    let state = web.state();
    assert_eq!(state["answers"]["demo:ASK"]["text"], "mine");
    assert_eq!(state["answers"]["demo:ASK"]["seq"], 1);
    assert_eq!(state["order"]["seq"], 0);

    // The row in effect stands behind more rows than one page holds.
    for _ in 0..1100 {
        web.keeper().add_row("router", forged.clone());
    }
    let (status, body) = web.answer(2, "demo:ASK", &["b"], "second", 1);
    assert_eq!(status, 200, "{body}");
    assert!(body["seq"].as_i64().unwrap() > 1100);
    assert_eq!(web.state()["answers"]["demo:ASK"]["text"], "second");
    assert_eq!(web.answer(3, "demo:ASK", &["a"], "", 1).0, 409);
}

#[test]
fn answer_is_saved_only_after_read_back() {
    for (fault, status) in [
        (Fault::Refuse, 502),
        (Fault::Lose, 504),
        (Fault::Alter, 502),
        (Fault::Park, 504),
    ] {
        let web = Web::new();
        web.keeper().fault = Some(fault);
        let (got, body) = web.answer(1, "demo:ASK", &["a"], "why", 0);
        assert_eq!((got, &body["saved"]), (status, &json!(false)), "{body}");
    }
    let web = Web::new();
    let (status, saved) = web.answer(1, "demo:ASK", &["a"], "why", 0);
    assert_eq!(status, 200, "{saved}");
    let row = web.keeper().rows[0].clone();
    let body = &row["body"];
    assert_eq!(
        (&row["to"], &row["trace_id"], &row["key"], &row["from"]),
        (
            &json!("demo-lead"),
            &json!("owner-answer"),
            &json!("demo:ASK"),
            &json!("owner-web")
        )
    );
    for (field, value) in [
        ("v", json!(1)),
        ("kind", json!("answer")),
        ("login", json!("owner")),
        ("source", json!("web")),
        ("options", json!(["a"])),
        ("labels", json!(["A"])),
        ("text", json!("why")),
        ("replaces", json!(0)),
        ("epoch", json!(1)),
    ] {
        assert_eq!(body[field], value, "{field}");
    }
    assert_eq!(body["question_sha256"].as_str().unwrap().len(), 64);
    assert_eq!(row["msg_id"].as_str().unwrap().len(), 64);
    assert_eq!(
        body["at"].as_str().unwrap().len(),
        "2026-01-02T03:04:05Z".len()
    );
    let expected = json!({"saved": true, "value": {"options": ["a"], "labels": ["A"], "text": "why"},
        "login": "owner", "at": body["at"], "seq": 1, "to": "demo-lead",
        "delivery": "unconfirmed"});
    assert_eq!(saved, expected);
}

fn order(web: &Web, id: u64, order: &[&str], replaces: i64) -> (u16, Value) {
    let body = json!({"request_id": uuid(id), "order": order, "replaces": replaces});
    web.send(&Request::post("/next/api/order", &body))
}

fn undo(web: &Web, id: u64, replaces: i64) -> (u16, Value) {
    let body = json!({"request_id": uuid(id), "replaces": replaces});
    web.send(&Request::post("/next/api/undo", &body))
}

#[test]
fn order_and_undo() {
    let web = Web::new();
    let start = json!({"order": ["demo", "tools"], "login": null, "at": null, "seq": 0});
    assert_eq!(
        (&web.state()["order"], &web.state()["can_undo"]),
        (&start, &json!(false))
    );
    assert_eq!(undo(&web, 1, 0).0, 422, "nothing was saved");

    let many: Vec<String> = (0..101).map(|n| format!("p{n}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    for bad in [
        &[] as &[&str],
        &many,
        &["demo", "demo"],
        &["Demo"],
        &["-a"],
        &["a b"],
        &[""],
    ] {
        assert_eq!(order(&web, 2, bad, 0).0, 422, "{bad:?}");
    }
    assert_eq!(web.keeper().posts, 0);

    let (status, first) = order(&web, 3, &["tools", "demo"], 0);
    assert_eq!(
        (status, &first["to"]),
        (200, &json!("owner-log")),
        "{first}"
    );
    assert_eq!(
        order(&web, 3, &["tools", "demo"], 0).1["seq"],
        first["seq"],
        "a repeat"
    );
    assert_eq!(order(&web, 3, &["demo"], 0).0, 409);
    assert_eq!(web.keeper().posts, 1);
    assert_eq!(
        order(&web, 4, &["demo"], 0).1["value"],
        json!(["tools", "demo"])
    );
    assert_eq!(order(&web, 5, &["demo", "extra"], 1).0, 200);
    assert_eq!(
        undo(&web, 6, 1).0,
        409,
        "an undo of an order that was replaced"
    );

    let (status, back) = undo(&web, 7, 2);
    assert_eq!(
        (status, &back["value"]),
        (200, &json!(["tools", "demo"])),
        "{back}"
    );
    assert_eq!(
        undo(&web, 7, 2).1["seq"],
        back["seq"],
        "a repeat undoes once"
    );
    assert_eq!(
        undo(&web, 8, 3).1["value"],
        json!(["demo", "extra"]),
        "undo of an undo"
    );
    let state = web.state();
    assert_eq!(state["order"]["order"], json!(["demo", "extra"]));
    assert_eq!(
        (&state["order"]["seq"], &state["can_undo"]),
        (&json!(4), &json!(true))
    );
    assert_eq!(web.keeper().rows[3]["body"]["undo_of"], 3);

    // The first saved order remembers the start value of its time, not of now.
    let other = Web::new();
    assert_eq!(order(&other, 1, &["tools"], 0).0, 200);
    let moved = other.instance("moved", "[\"changed\"]", super::support::own_uid);
    let body = json!({"request_id": uuid(2), "replaces": 1});
    let undone = super::support::send(&moved, &Request::post("/next/api/undo", &body)).unwrap();
    assert_eq!(undone.1["value"], json!(["demo", "tools"]), "{}", undone.1);
}
