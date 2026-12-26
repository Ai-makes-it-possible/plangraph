//! Settings edits use the owner service and its Keeper message chain.
use super::support::{call, uuid, Request, Web, OWNER};
use serde_json::{json, Value};

const PATH: &str = "/next/api/setting";
const BATCH: &str = "deploy/feeder/policy.toml#batch_max_items";

/// A request to replace the current wish for a setting.
fn edit(id: u64, key: &str, value: Value, replaces: i64) -> Request {
    Request::post(
        PATH,
        &json!({
            "request_id": uuid(id), "key": key, "value": value, "before": 6, "replaces": replaces,
        }),
    )
}

/// A wish and its undo each write one named, dated event, even if their replies are retried.
#[test]
fn a_settings_wish_is_kept_once_and_can_be_undone() {
    let web = Web::new();
    let request = edit(1, BATCH, json!(3), 0);
    let saved = web.send(&request);
    assert_eq!(saved.0, 200, "{:?}", saved.1);
    assert_eq!(web.send(&request), saved);
    let seq = saved.1["seq"].as_i64().unwrap();
    let state = web.state();
    assert_eq!(state["settings"][BATCH]["value"], 3);
    assert_eq!(state["settings"][BATCH]["seq"], seq);
    assert_eq!(state["settings"][BATCH]["login"], OWNER);
    let other = web.send(&edit(1, BATCH, json!(4), seq));
    assert_eq!(other.0, 409);
    let undo = edit(2, BATCH, Value::Null, seq);
    let undone = web.send(&undo);
    assert_eq!(undone.0, 200, "{:?}", undone.1);
    assert_eq!(web.send(&undo), undone);
    assert_eq!(web.state()["settings"][BATCH]["value"], Value::Null);
    let keeper = web.keeper();
    assert_eq!(keeper.posts, 2);
    assert_eq!(keeper.rows[0]["key"], BATCH);
    assert_eq!(keeper.rows[0]["body"]["login"], OWNER);
    assert!(keeper.rows[0]["body"]["at"].as_str().is_some());
}

/// A non-editable key or invalid feeder value is refused before any Keeper append.
#[test]
fn settings_edits_refuse_unlisted_keys_and_wrong_values() {
    let web = Web::new();
    for (key, value, reason) in [
        ("deploy/feeder/policy.toml#live_host", json!(3), "read-only"),
        ("configuration/elsewhere.toml#secret", json!(3), "read-only"),
        (BATCH, json!(21), "1"),
        (BATCH, json!("a lot"), "integer"),
    ] {
        let (status, body) = web.send(&edit(1, key, value, 0));
        assert_eq!(status, 422, "{key}: {body}");
        assert!(body["reason"].as_str().unwrap().contains(reason), "{body}");
    }
    assert_eq!(web.keeper().posts, 0);
}

/// Readers, other logins, and requests bound to a different login cannot save a wish.
#[test]
fn only_the_namesake_owner_can_write_settings() {
    let web = Web::new();
    let socket =
        super::profiles::service(&web, "settings-readers", "", "guest = [\"demo\"]\n").unwrap();
    for request in [
        edit(1, BATCH, json!(4), 0).with("Remote-User", "guest"),
        edit(1, BATCH, json!(4), 0).with("Remote-User", "stranger"),
        edit(1, BATCH, json!(4), 0).with("Plangraph-Login", "guest"),
        edit(1, BATCH, json!(4), 0).without("Plangraph-Login"),
    ] {
        assert_eq!(call(&socket, &request).0, 403);
    }
    assert_eq!(web.keeper().posts, 0);
}

/// A format the service cannot read keeps the head revision, and a failed scan keeps the bounds.
#[test]
fn settings_state_distinguishes_unreadable_rows_from_an_unavailable_chain() {
    let web = Web::new();
    assert_eq!(web.send(&edit(1, BATCH, json!(3), 0)).0, 200);
    {
        let mut keeper = web.keeper();
        let mut row = keeper.rows[0].clone();
        row["body"]["v"] = json!(2);
        row["body"]["replaces"] = json!(1);
        keeper.add_row("owner-web", row);
    }
    let state = web.state();
    assert_eq!(
        state["settings"][BATCH],
        json!({"seq": 2, "unreadable": true})
    );
    assert!(state.get("settings_unreadable").is_none());
    web.keeper().settings_broken = true;
    let state = web.state();
    assert_eq!(state["settings_unreadable"], true);
    assert!(state.get("settings").is_none());
    assert_eq!(
        state["editable_settings"][BATCH],
        json!({"min": 1, "max": 20})
    );
}

#[path = "settings_forge.rs"]
mod forge;
