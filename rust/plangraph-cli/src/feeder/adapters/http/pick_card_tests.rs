use super::http_response;

/// Only a missing Keeper card row gets the named, retryable selection hold.
#[test]
fn pick_card_missing_is_distinct_from_unavailable() {
    let route = "show?fmt=json&pick_card=1&key=demo%3AONE";
    let reply = |body: &str, status| {
        http_response(format!("{body}\n{status}").as_bytes(), route).unwrap_err()
    };
    assert_eq!(
        reply(
            r#"{"error":"not_found","msg":"no card for 'demo:ONE'"}"#,
            404
        ),
        "item_card_missing"
    );
    assert_ne!(
        reply(r#"{"error":"not_found","msg":"no item 'demo:ONE'"}"#, 404),
        "item_card_missing"
    );
    assert_ne!(
        reply(r#"{"error":"unavailable","msg":"cannot read card"}"#, 503),
        "item_card_missing"
    );
}
