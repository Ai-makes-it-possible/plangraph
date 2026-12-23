//! A POST answered before its body is read must not turn that body into the next request.
use super::{json, Keeper, Value};

/// Every early POST answer is followed, on the same pooled client, by a JSON refusal.
#[test]
fn an_unread_post_body_never_becomes_the_next_request() {
    let Some(mut keeper) = Keeper::new() else {
        return;
    };
    keeper.start();
    let router = keeper.router.clone();
    let router = Some(router.as_str());
    for (route, token, status) in [
        ("/v1/show", router, 405),
        ("/v1/no_such_verb", router, 404),
        ("/nothing", router, 404),
        ("/v1/health", router, 200),
        ("/v1/claim", None, 401),
    ] {
        let (posted, reply) = keeper.request("POST", route, token, json!({}));
        assert_eq!(posted, status, "{route}: {reply}");
        let (next, refusal) = keeper.request("GET", "/v1/ready", None, Value::Null);
        assert_eq!(
            (next, refusal["error"].as_str()),
            (401, Some("forbidden")),
            "after POST {route}"
        );
    }
    let answered = keeper
        .agent
        .post(format!("{}/v1/claim", keeper.base))
        .header("Authorization", format!("Bearer {}", keeper.router))
        .send_json(json!({"key":"demo:ABSENT"}))
        .unwrap();
    assert!(
        answered.headers().get("connection").is_none(),
        "a POST whose body was read keeps its connection"
    );
}
