use super::*;
use pg_worker_core::review_split::{validate_review_join, ReviewManifest, ReviewPart, SeatVerdict};
use pg_worker_core::run::record::Status;

const URL: &str = "https://gateway.invalid";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const RUN: &str = "run-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const JOB: &str = "job-aaaaaaaa";

/// Emulate the gateway response to this attempt's actual session-tag query.
fn matched(url: &Url) -> Result<Value, &'static str> {
    assert_eq!(url.path(), "/api/usage/call-logs");
    let tag = url
        .query_pairs()
        .find(|(key, _)| key == "sessionTag")
        .unwrap()
        .1;
    Ok(json!([
        {"sessionTag":"another-attempt","status":200,"model":"opencode-go/unrelated"},
        {"sessionTag":tag,"status":"429","model":"opencode-go/unrelated"},
        {"sessionTag":tag,"status":200,"provider":"opencode-go","model":"muse-ember-1.1-free",
            "finishReason":"stop"}
    ]))
}

/// Return a successful row for the right session and the wrong served model.
fn wrong_model(url: &Url) -> Result<Value, &'static str> {
    let tag = url
        .query_pairs()
        .find(|(key, _)| key == "sessionTag")
        .unwrap()
        .1;
    Ok(json!([{"sessionTag":tag,"status":200,"model":"opencode-go/subq-savant-1.4-free"}]))
}

/// Return no evidence for the query's session.
fn missing(_: &Url) -> Result<Value, &'static str> {
    Ok(
        json!([{"sessionTag":"other-attempt","status":200,"model":"opencode-go/muse-ember-1.1-free"}]),
    )
}

/// Build the same provider config shape as the launch adapter.
fn launch(model: &str, provider: &str, endpoint: Option<&str>) -> LaunchSpec {
    let mut block = json!({"options":{"headers":{"x-omniroute-session-id":"old"}}});
    if let Some(endpoint) = endpoint {
        block["settings"] = json!({"baseURL":endpoint});
    }
    let cfg = json!({"providers":{(provider):block}});
    serde_json::from_value(json!({
        "argv":["opencode","run","--model",model], "cwd":".", "stdin":null,
        "env":{"OPENCODE_CONFIG_CONTENT":cfg.to_string()},
    }))
    .unwrap()
}

/// Exercise the saved completion path before presenting records to the existing join.
fn completed(fetch: Fetch) -> (ReviewManifest, Value) {
    let state = tempfile::tempdir().unwrap();
    let manifest = ReviewManifest {
        base: "b".repeat(40),
        head: HEAD.into(),
        criteria_digest: String::new(),
        parts: [None, Some("integration".into())]
            .into_iter()
            .map(|name| ReviewPart {
                name,
                dependency_digest: String::new(),
                paths: vec!["src/item.rs".into()],
                hunks: vec![],
                changed_lines: 1,
                file_count: 1,
                digest: "fixture-patch".into(),
            })
            .collect(),
    };
    let leg = json!({"id":"opencode-go-muse-ember","harness":"opencode",
        "family":"muse","model":"opencode-go/muse-ember-1.1-free"});
    let mut spec = launch(leg["model"].as_str().unwrap(), "opencode-go", Some(URL));
    let mut attempt = bind_attempt(&mut spec, &leg, RUN, JOB, || Some(URL.into())).unwrap();
    attempt.fetch = fetch;
    attempt.delay = Duration::ZERO;
    let config: Value = serde_json::from_str(&spec.env["OPENCODE_CONFIG_CONTENT"]).unwrap();
    let provider = &config["providers"]["opencode-go"];
    let tag = format!("plangraph-{RUN}-{JOB}");
    assert_eq!(provider["headers"][SESSION_HEADER], tag);
    assert_eq!(provider["options"]["headers"][SESSION_HEADER], tag);
    let mut record = crate::runs::create(state.path(), RUN, "fixture", json!({
        "role":"review","attempts":[{"leg":leg}],"job_id":JOB,"head_sha":HEAD,"exit_code":0,
        "review_group":{"head":HEAD,"manifest_digest":manifest.digest(),"patch_digest":"fixture-patch","index":1},
        "stdout_tail":format!("HEAD: {HEAD}\nFILES READ: src/item.rs\nTEST-GAMING: no\nVERDICT: PASS\n")
    }), Status::Running).unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    crate::runs::finish_with_allowlist(
        &mut record,
        Status::Completed,
        &leg,
        1,
        &Default::default(),
        &Value::Null,
        Some(&attempt),
    );
    record.transition(Status::Completed, 2.0).unwrap();
    record.save().unwrap();
    let value = crate::records::read_local_record(state.path(), RUN)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    (manifest, value)
}

/// The gateway producer supplies both the saved attempt and the exact-head join.
#[test]
fn gateway_call_log_fixture_produces_counted_scoped_vote() {
    let (manifest, seat) = completed(matched);
    for row in [&seat, &seat["attempts"][0]] {
        assert_eq!(row["served_model"], "opencode-go/muse-ember-1.1-free");
        assert_eq!(row["served_family"], "muse");
        assert_eq!(row["witness_kind"], WITNESS_KIND);
        assert_eq!(row["finish_reason"], "stop");
    }
    let mut seats = vec![seat.clone()];
    for (family, leg, index) in [
        ("subq", "opencode-go-subq-savant", 1),
        ("muse", "opencode-go-muse-ember", 2),
        ("subq", "opencode-go-subq-savant", 2),
    ] {
        let mut fixture = seat.clone();
        fixture["run_id"] = json!(format!("run-{family}{index}"));
        fixture["chosen_leg"]["id"] = json!(leg);
        fixture["chosen_leg"]["family"] = json!(family);
        fixture["served_family"] = json!(family);
        if family == "subq" {
            fixture["served_model"] = json!("opencode-go/subq-savant-1.4-free");
        }
        fixture["review_group"]["index"] = json!(index);
        seats.push(fixture);
    }
    let joined = json!({"manifest":manifest,"manifest_digest":manifest.digest(),"seats":seats});
    assert_eq!(
        validate_review_join(&joined, HEAD, &[]),
        Ok(SeatVerdict::Pass)
    );
}

/// Missing and mismatching rows cannot publish a successful serving witness.
#[test]
fn gateway_call_log_missing_and_mismatching_rows_stay_unwitnessed() {
    for (fetch, reason) in [
        (missing as Fetch, NO_ROWS),
        (wrong_model as Fetch, MODEL_MISMATCH),
    ] {
        let (_, seat) = completed(fetch);
        for row in [&seat, &seat["attempts"][0]] {
            assert_eq!(row["served_model"], "unwitnessed");
            assert_eq!(row["served_witness_reason"], reason);
            assert!(row["witness_kind"].is_null());
        }
    }
}

/// Select the provider actually used by the command and block mismatched endpoints.
#[test]
fn gateway_call_log_binding_distinguishes_gateway_and_direct_launches() {
    for (provider, model) in [
        ("opencode", "opencode/deepseek-v4.1-flash-free"),
        ("opencode-go", "opencode-go/muse-ember-1.1-free"),
        ("mimo", "mimo/mimo-v2.6-pro"),
        ("omniroute", "omniroute/opencode-go/muse-ember-1.1-free"),
    ] {
        let leg = json!({"harness":"opencode","model":model});
        let mut through = launch(model, provider, Some(URL));
        assert!(
            bind_attempt(&mut through, &leg, RUN, JOB, || Some(URL.into()))
                .unwrap()
                .binding
                .is_ok()
        );
        let mut direct = launch(model, provider, None);
        assert!(
            bind_attempt(&mut direct, &leg, RUN, JOB, || Some(URL.into()))
                .unwrap()
                .binding
                .is_err()
        );
        let mut different = launch(model, provider, Some("https://other.invalid"));
        assert!(
            bind_attempt(&mut different, &leg, RUN, JOB, || Some(URL.into()))
                .unwrap()
                .binding
                .is_err()
        );
    }
}
