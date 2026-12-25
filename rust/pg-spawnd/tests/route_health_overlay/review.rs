//! A review spawn whose selected smart seat is closed.

use super::*;

const SMART: &str = "agy-gemini-4-hydrogen-high";
const PAIR: [&str; 2] = ["opencode-go-deepseek-v4-flash", "opencode-go-muse-ember"];

/// The `first_leg` of every recorded review run.
fn launched(f: &Fixture) -> Vec<String> {
    let Ok(runs) = std::fs::read_dir(f.state.path().join("runs")) else {
        return Vec::new();
    };
    let mut legs: Vec<String> = runs
        .filter_map(|run| std::fs::read(run.unwrap().path().join("record.json")).ok())
        .map(|bytes| serde_json::from_slice::<Value>(&bytes).unwrap())
        .map(|record| record["plan"]["first_leg"]["id"].as_str().unwrap().into())
        .collect();
    legs.sort();
    legs
}

#[test]
fn a_closed_smart_seat_is_refused_or_takes_the_fallback_pair() {
    let smart = leg(SMART, "t1", "google", "claude", "pool/one");
    let ordinary = leg("ordinary", "t1", "zai", "claude", "m-ordinary");
    let legs = [
        smart.clone(),
        ordinary,
        leg(PAIR[0], "t2", "deepseek", "claude", "m-deepseek"),
        leg(PAIR[1], "t2", "muse", "claude", "m-muse"),
    ];
    let mut adapter = plan(&legs);
    adapter["review_seats"] = json!([smart]);
    adapter["seat_coverage"] = json!([{"leg":SMART}]);
    adapter["smart_review_candidates"] = json!([SMART]);
    adapter["reasons"] = json!(["smart_review_seat"]);
    let gateway = Gateway::closed();
    let mut f = Fixture::new(&adapter);
    let provider = json!({"version":1,
        "gateways":{"default":{"base_url":gateway.url,"credential_file":f.key()}},
        "legs":{SMART:{"model":"pool/one","harness":"claude","gateway":"default",
                       "breaker":null,"window_model":"pool/one"}}});
    f.configure(&switches("on", "on", &provider));
    let request = json!({"prompt":"review","card":{"x":1},"role":"review",
        "writer_families":["openai"],"wait_seconds":10,"verbose":true});

    let mut strict = request.clone();
    strict["no_fallthrough"] = json!(true);
    let reply = f.call("spawn", strict);
    let message = reply["error"]["message"].as_str().unwrap_or_default();
    assert!(message.starts_with("seat_leg_limited:"), "{reply}");
    assert_eq!(launched(&f), Vec::<String>::new());

    let reply = f.call("spawn", request);
    assert!(reply.get("error").is_none(), "{reply}");
    assert_eq!(launched(&f), PAIR, "{reply}");
}
