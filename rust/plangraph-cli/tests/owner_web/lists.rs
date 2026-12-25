//! LIFT-GATE-VERB-CORE: the lift list of a question as the page gets it, and the hash that an
//! answer keeps of the list that was shown.
use super::profiles::{service, state};
use super::stub::Keeper;
use super::support::{answer, call, Web, OWNER};
use serde_json::{json, Value};

const SHOWN: &str = "5f0c1b7e9a3d4c2b8e6f1a0d9c8b7a6f5e4d3c2b1a0f9e8d7c6b5a4f3e2d1c0b";

/// The list of the question every stub keeper starts with, as `lift_list` returns it.
fn listed(sha256: &str) -> Value {
    json!({"key": "demo:ASK", "option": "a", "sha256": sha256, "items": [
        {"key": "demo:ONE", "title": "The first"}, {"key": "tools:TWO", "title": "The second"}]})
}

/// One answer of the page that showed the list with the hash `shown`, or no list at all.
fn save(web: &Web, id: u64, shown: Option<&str>) -> (u16, Value) {
    let mut request = answer(id, "demo:ASK", &["a"], "", 0);
    if let Some(shown) = shown {
        request = request.field("lift_shown", json!(shown));
    }
    web.send(&request)
}

#[test]
fn the_state_shows_the_list_and_the_answer_stores_its_hash() {
    let web = Web::new();
    web.keeper().lists = Some(vec![listed(SHOWN)]);
    let mut shown = listed(SHOWN);
    shown.as_object_mut().unwrap().remove("key");
    assert_eq!(web.state()["lists"], json!({ "demo:ASK": shown }));

    // Another list than the one in effect, or none at all, is a changed question.
    let other = "0".repeat(64);
    for (id, hash) in [(1, Some(other.as_str())), (2, None)] {
        let (status, reply) = save(&web, id, hash);
        assert_eq!((status, &reply["changed"]), (409, &json!(true)), "{reply}");
    }
    assert_eq!(web.keeper().posts, 0);

    let (status, reply) = save(&web, 3, Some(SHOWN));
    assert_eq!(status, 200, "{reply}");
    assert_eq!(web.keeper().rows[0]["body"]["lift_sha256"], SHOWN);
    // The identical request is answered from the stored row; another list is another request.
    assert_eq!(save(&web, 3, Some(SHOWN)).0, 200);
    let (status, reply) = save(&web, 3, Some(&other));
    assert_eq!(reply["reason"], "request_id was used for something else");
    assert_eq!((status, web.keeper().posts), (409, 1));
}

/// An old keeper, or one rolled back, knows no list: nothing is shown, and a page that did
/// show one saves nothing.
#[test]
fn a_keeper_without_the_verb_shows_no_list_and_takes_no_shown_list() {
    let web = Web::new();
    web.keeper().lists = Some(vec![listed(SHOWN)]);
    assert!(web.state()["lists"]["demo:ASK"].is_object());
    web.keeper().lists = None;
    let (status, reply) = save(&web, 1, Some(SHOWN));
    assert_eq!((status, &reply["changed"]), (409, &json!(true)), "{reply}");
    assert_eq!(web.keeper().posts, 0);
    assert!(web.state().get("lists").is_none());

    let (status, reply) = save(&web, 2, None);
    assert_eq!(status, 200, "{reply}");
    let body = web.keeper().rows[0]["body"].clone();
    assert!(body.get("lift_sha256").is_none(), "{body}");
}

/// The list or the keeper changes after the service has looked and before it writes: the one
/// write that checks and appends refuses, and nothing is stored.
#[test]
fn a_list_or_a_keeper_changed_before_the_write_stores_nothing() {
    let rolled_back: fn(&mut Keeper) = |keeper| keeper.lists = None;
    let rewritten: fn(&mut Keeper) = |keeper| keeper.lists = Some(vec![listed(&"0".repeat(64))]);
    for then in [rolled_back, rewritten] {
        let web = Web::new();
        web.keeper().lists = Some(vec![listed(SHOWN)]);
        web.keeper().after_lists = Some(then);
        let (status, reply) = save(&web, 1, Some(SHOWN));
        assert_eq!((status, &reply["changed"]), (409, &json!(true)), "{reply}");
        assert!(web.keeper().rows.is_empty());
    }
}

/// Lift lists are owner data. The test login cannot attach a lift to its isolated save.
#[test]
fn only_the_owner_sees_and_can_answer_with_a_lift_list() {
    let web = Web::new();
    let socket = service(
        &web,
        "lift-rights",
        "test_login = \"probe\"\ntest_key = \"demo:ASK\"\n",
        "guest = [\"demo\"]\n",
    )
    .unwrap();
    let digest = "a".repeat(64);
    web.keeper().lists = Some(vec![json!({
        "key": "demo:ASK", "option": "a", "sha256": digest, "items": []
    })]);
    assert_eq!(state(&socket, OWNER)["lists"]["demo:ASK"]["sha256"], digest);
    for login in ["guest", "visitor", "probe"] {
        assert!(state(&socket, login).get("lists").is_none(), "{login}");
    }
    let test = answer(1, "demo:ASK", &["a"], "", 0).with("Remote-User", "probe");
    assert_eq!(
        call(&socket, &test.clone().field("lift_shown", json!(digest))).0,
        409
    );
    assert_eq!(web.keeper().posts, 0);
    assert_eq!(call(&socket, &test).0, 200);
    assert_eq!(web.keeper().rows[0]["trace_id"], "owner-test");
    assert_eq!(
        call(&socket, &test.field("lift_shown", json!(digest))).0,
        409
    );
}
