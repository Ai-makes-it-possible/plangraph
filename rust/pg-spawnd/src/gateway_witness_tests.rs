use super::*;
use pg_worker_core::review_split::{validate_review_join, ReviewManifest, ReviewPart, SeatVerdict};
use pg_worker_core::run::record::Status;

const URL: &str = "https://gateway.invalid";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const RUN: &str = "run-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const JOB: &str = "job-aaaaaaaa";
const MUSE: &str = "opencode-go/muse-ember-1.1-free";
const SUBQ: &str = "opencode-go/subq-savant-1.4-free";

#[path = "gateway_finish_record_tests.rs"]
mod finish_record;

/// Emulate the gateway response to this attempt's actual session-tag query.
fn matched(url: &Url) -> Result<Value, &'static str> {
    Ok(matching_row(url, MUSE))
}

/// Return a separate response-side witness for SubQ.
fn matched_subq(url: &Url) -> Result<Value, &'static str> {
    Ok(matching_row(url, SUBQ))
}

/// Build a successful row for the supplied model and the actual session tag.
fn matching_row(url: &Url, model: &str) -> Value {
    assert_eq!(url.path(), "/api/usage/call-logs");
    let tag = url
        .query_pairs()
        .find(|(key, _)| key == "sessionTag")
        .unwrap()
        .1;
    json!([
        {"sessionTag":"another-attempt","status":200,"model":"opencode-go/unrelated"},
        {"sessionTag":tag,"status":"429","model":"opencode-go/unrelated"},
        {"sessionTag":tag,"status":200,"provider":"opencode-go","model":model,
            "finishReason":"stop"}
    ])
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
    let mut block = json!({
        "headers":{"X-OmniRoute-Session-ID":"old","x-omniroute-session-id":"other","retained":"yes"},
        "options":{"headers":{"X-OmniRoute-Session-ID":"old"}}
    });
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

/// Build the manifest for both producer and join fixtures.
fn manifest() -> ReviewManifest {
    ReviewManifest {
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
    }
}

/// Save one real completion from a fresh launch, run and attempt binding.
fn completed(manifest: &ReviewManifest, index: usize, family: &str, fetch: Fetch) -> Value {
    let state = tempfile::tempdir().unwrap();
    let (id, model) = if family == "muse" {
        ("opencode-go-muse-ember", MUSE)
    } else {
        ("opencode-go-subq-savant", SUBQ)
    };
    let run = format!("run-{:032x}", index * 2 + usize::from(family == "subq"));
    let leg = json!({"id":id,"harness":"opencode","family":family,"model":model});
    let mut spec = launch(leg["model"].as_str().unwrap(), "opencode-go", Some(URL));
    let mut attempt = bind_attempt(&mut spec, &leg, &run, JOB, || Some(URL.into())).unwrap();
    attempt.fetch = fetch;
    attempt.delay = Duration::ZERO;
    let config: Value = serde_json::from_str(&spec.env["OPENCODE_CONFIG_CONTENT"]).unwrap();
    let provider = &config["providers"]["opencode-go"];
    let tag = format!("plangraph-{run}-{JOB}");
    assert_eq!(
        provider["headers"],
        json!({(SESSION_HEADER):tag,"retained":"yes"})
    );
    assert_eq!(
        provider["options"]["headers"],
        json!({(SESSION_HEADER):tag})
    );
    let mut record = crate::runs::create(state.path(), &run, "fixture", json!({
        "role":"review","attempts":[{"leg":leg}],"job_id":JOB,"head_sha":HEAD,"exit_code":0,
        "review_group":{"head":HEAD,"manifest_digest":manifest.digest(),"patch_digest":"fixture-patch","index":index},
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
    crate::records::read_local_record(state.path(), &run)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message))
}

/// The gateway producer supplies both the saved attempt and the exact-head join.
#[test]
fn gateway_call_log_fixture_produces_counted_scoped_vote() {
    let manifest = manifest();
    let mut seats = Vec::new();
    for index in 1..=2 {
        for (family, model, fetch) in [
            ("muse", MUSE, matched as Fetch),
            ("subq", SUBQ, matched_subq as Fetch),
        ] {
            let seat = completed(&manifest, index, family, fetch);
            for row in [&seat, &seat["attempts"][0]] {
                assert_eq!(row["served_model"], model);
                assert_eq!(row["served_family"], family);
                assert_eq!(row["witness_kind"], WITNESS_KIND);
                assert_eq!(row["finish_reason"], "stop");
            }
            seats.push(seat);
        }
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
        let seat = completed(&manifest(), 1, "muse", fetch);
        for row in [&seat, &seat["attempts"][0]] {
            assert_eq!(row["served_model"], "unwitnessed");
            assert_eq!(row["served_witness_reason"], reason);
            assert!(row["witness_kind"].is_null());
        }
    }
}

/// A late terminal row can follow both transport errors and in-progress rows.
#[test]
fn gateway_call_log_retries_fetch_errors_and_nonterminal_rows() {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    static READS: AtomicUsize = AtomicUsize::new(0);
    fn late(url: &Url) -> Result<Value, &'static str> {
        let mut rows = matched(url)?;
        match READS.fetch_add(1, Relaxed) {
            0 => Err("transient HTTP error"),
            1 => {
                rows[2]["finishReason"] = json!("tool_calls");
                Ok(rows)
            }
            2 => Ok(rows),
            _ => panic!("witness exceeded its read budget"),
        }
    }
    let seat = completed(&manifest(), 1, "muse", late);
    assert_eq!(seat["witness_kind"], WITNESS_KIND);
    assert_eq!(seat["finish_reason"], "stop");
    assert_eq!(READS.load(Relaxed), 3);
}

/// Malformed list responses leave the last observed serving evidence intact.
#[test]
fn gateway_call_log_keeps_observed_row_after_malformed_response() {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    static READS: AtomicUsize = AtomicUsize::new(0);
    fn malformed_after_row(url: &Url) -> Result<Value, &'static str> {
        match READS.fetch_add(1, Relaxed) {
            0 => {
                let mut rows = matched(url)?;
                rows[2]["finishReason"] = json!("tool_calls");
                Ok(rows)
            }
            1 => Ok(json!({"error":"call log unavailable"})),
            2 => Err("transient HTTP error"),
            _ => panic!("witness exceeded its read budget"),
        }
    }
    let seat = completed(&manifest(), 1, "muse", malformed_after_row);
    assert_eq!(seat["witness_kind"], WITNESS_KIND);
    assert_eq!(seat["finish_reason"], "tool_calls");
    assert_eq!(READS.load(Relaxed), 3);
}

/// Older successes cannot substitute for a failed latest tagged call.
#[test]
fn gateway_call_log_refuses_a_failed_latest_row() {
    fn failed_last(url: &Url) -> Result<Value, &'static str> {
        let mut rows = matched(url)?;
        rows.as_array_mut().unwrap().swap(1, 2);
        Ok(rows)
    }
    let seat = completed(&manifest(), 1, "muse", failed_last);
    assert_eq!(seat["served_model"], "unwitnessed");
    assert!(seat["finish_reason"].is_null());
}

/// Multiple successful served identities for one tag cannot attest the admitted model.
#[test]
fn gateway_call_log_refuses_ambiguous_models() {
    fn ambiguous(url: &Url) -> Result<Value, &'static str> {
        let mut rows = matched(url)?;
        rows[1]["status"] = json!(200);
        Ok(rows)
    }
    let seat = completed(&manifest(), 1, "muse", ambiguous);
    assert_eq!(seat["served_model"], "unwitnessed");
    assert_eq!(
        seat["served_witness_reason"],
        "ambiguous: call log rows name multiple served models"
    );
}

/// Detail rows must use the latest call's safe id, tag and serving identity.
#[test]
fn gateway_call_log_reads_a_matching_detail_row() {
    fn detail(url: &Url) -> Result<Value, &'static str> {
        if url.path() == "/api/usage/call-logs/final-call" {
            assert!(url.query().is_none());
            return Ok(
                json!({"id":"final-call","sessionTag":format!("plangraph-run-{:032x}-{JOB}", 2),
                "status":200,"model":MUSE,"responseBody":{"choices":[{"finish_reason":"stop"}]}}),
            );
        }
        let mut rows = matched(url)?;
        rows[2]["id"] = json!(99);
        rows[2]["createdAt"] = json!("2026-01-01T00:00:00Z");
        rows[2]["finishReason"] = json!("tool_calls");
        let mut final_row = rows[2].clone();
        final_row["id"] = json!("final-call");
        final_row["createdAt"] = json!(1_767_225_601_000_i64);
        final_row["finishReason"] = Value::Null;
        rows.as_array_mut().unwrap().insert(0, final_row);
        Ok(rows)
    }
    let seat = completed(&manifest(), 1, "muse", detail);
    assert_eq!(seat["finish_reason"], "stop");
}

/// Unsafe path segments cannot trigger a detail fetch.
#[test]
fn gateway_call_log_refuses_unsafe_detail_ids() {
    fn unsafe_id(url: &Url) -> Result<Value, &'static str> {
        let mut rows = matched(url)?; // Asserts that only the list endpoint was called.
        rows[2]["id"] = json!("../invalid");
        rows[2]["finishReason"] = Value::Null;
        Ok(rows)
    }
    let seat = completed(&manifest(), 1, "muse", unsafe_id);
    assert_eq!(seat["served_model"], MUSE);
    assert!(seat["finish_reason"].is_null());
}

/// Management credentials can go only to a trusted endpoint.
#[test]
fn management_base_refuses_userinfo_queries_and_remote_plain_http() {
    for endpoint in [
        "https://user:password@gateway.invalid/v1",
        "https://gateway.invalid/v1?unexpected=1",
        "http://gateway.invalid/v1",
    ] {
        assert!(management_base(endpoint).is_none(), "{endpoint}");
    }
    assert_eq!(
        management_base("http://127.0.0.1:1234/prefix/v1/")
            .unwrap()
            .as_str(),
        "http://127.0.0.1:1234/prefix"
    );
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
