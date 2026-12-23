use super::*;

const RUN: &str = "run-seat";

fn head() -> String {
    "a".repeat(40)
}

/// A finished, admitted SubQ seat of the route with every proof in place.
fn record() -> Value {
    json!({
        "run_id":RUN,"role":"review","status":"completed","exit_code":0,
        "given_writer_families":["openai"],
        "request":{"verdict_binding":{"key":"demo:ONE","epoch":1,"round":1,
            "head":head(),"seat_run":RUN}},
        "seat_verdict_scope":{"base":"b".repeat(40),"paths":["src/lib.rs"]},
        "attempts":[{"status":"completed","witness_kind":"response-side-gateway-call-log",
            "served_model":"subq-savant","served_family":"subq","finish_reason":"stop"}],
    })
}

fn answer(body: &str, verdict: &str) -> String {
    format!(
        "FILES READ: src/lib.rs\nTESTS: cargo test: ok\n{body}\nTEST-GAMING: no\nHEAD: {}\nVERDICT: {verdict}\n",
        head()
    )
}

const LOW: &str = "LOW src/lib.rs:3 - the name is unclear - rename it";

/// The reason a decision holds no vote, or the vote itself as a word.
fn outcome(record: &Value, answer: &str) -> String {
    let decision = decision(record, Some(answer));
    match decision["ok"].as_bool() {
        Some(true) => "pass".into(),
        Some(false) => "fix".into(),
        None => decision["no_vote"].as_str().unwrap().into(),
    }
}

#[test]
fn a_checked_nonblocking_finding_allows_a_pass() {
    let decision = decision(&record(), Some(&answer(LOW, "ACCEPT")));
    assert_eq!(decision["ok"], true, "{decision}");
    assert_eq!(decision["family"], "subq");
    assert_eq!(decision["binding"], record()["request"]["verdict_binding"]);
    assert_eq!(
        decision["reason"],
        format!(
            "seat subq-savant PASS head {} run {RUN}\ncovers: openai",
            head()
        )
    );
}

#[test]
fn empty_and_zero_finding_answers_have_no_vote() {
    for body in [
        "",
        "No findings.",
        "HIGH: none",
        "> LOW src/lib.rs:3 - quoted - ignore",
        "```\nLOW src/lib.rs:3 - example - ignore\n```",
        "LOW other.rs:3 - outside the reviewed change - ignore",
        "TESTS: LOW",
    ] {
        assert_eq!(
            outcome(&record(), &answer(body, "ACCEPT")),
            "no_validated_finding",
            "{body}"
        );
    }
    assert_eq!(outcome(&record(), ""), "no_checked_verdict");
    assert_eq!(
        outcome(&record(), &format!("HEAD: {}\nVERDICT: ACCEPT\n", head())),
        "no_validated_finding"
    );
    assert_eq!(
        outcome(&record(), &answer("", "REQUEST_CHANGES")),
        "no_validated_finding"
    );
}

#[test]
fn a_blocking_finding_asks_for_changes_and_is_named() {
    let body = "HIGH src/lib.rs:3 - the lock is never released - drop the guard";
    for verdict in ["ACCEPT", "REQUEST_CHANGES"] {
        let decision = decision(&record(), Some(&answer(body, verdict)));
        assert_eq!(decision["ok"], false, "{decision}");
        let reason = decision["reason"].as_str().unwrap();
        assert!(reason.contains(" FIX head "), "{reason}");
        assert!(
            reason.contains("HIGH src/lib.rs:3 the lock is never released"),
            "{reason}"
        );
    }
}

#[test]
fn an_unproven_attempt_earns_nothing() {
    let good = answer(LOW, "ACCEPT");
    assert_eq!(outcome(&record(), &good), "pass");
    type Change = fn(&mut Value);
    let cases: [(Change, &str); 11] = [
        (|r| r["status"] = json!("failed"), "run_not_completed"),
        (|r| r["exit_code"] = json!(6), "run_not_completed"),
        (|r| r["survivors"] = json!([1]), "run_not_completed"),
        (
            |r| r["run_id"] = json!("run-other"),
            "admission_of_another_run",
        ),
        (|r| r["head_sha"] = json!("c".repeat(40)), "head_differs"),
        (
            |r| r["checked_review_repository"] = json!("demo"),
            "checked_result_refused",
        ),
        (
            |r| r["attempts"][0]["finish_reason"] = json!("length"),
            "no_serving_witness",
        ),
        (
            |r| r["attempts"][0]["witness_kind"] = json!("record-chosen-leg"),
            "no_serving_witness",
        ),
        (
            |r| r["attempts"] = json!([r["attempts"][0].clone(), {"status":"failed"}]),
            "no_serving_witness",
        ),
        (
            |r| r["given_writer_families"] = json!(["subq"]),
            "reviewer_family_not_independent",
        ),
        (
            |r| r["given_writer_families"] = json!([]),
            "unknown_writer_family",
        ),
    ];
    for (change, expected) in cases {
        let mut record = record();
        change(&mut record);
        assert_eq!(outcome(&record, &good), expected);
    }
}

#[test]
fn a_pass_needs_its_read_test_and_gaming_lines() {
    let good = answer(LOW, "ACCEPT");
    for (from, to, expected) in [
        (
            "FILES READ: src/lib.rs",
            "FILES READ: none",
            "no_repository_read",
        ),
        (
            "TEST-GAMING: no",
            "TEST-GAMING: yes - a skipped test",
            "test_gaming_not_cleared",
        ),
        ("HEAD: a", "HEAD: c", "no_checked_verdict"),
    ] {
        assert_eq!(
            outcome(&record(), &good.replacen(from, to, 1)),
            expected,
            "{to}"
        );
    }
}

#[test]
fn keeper_families_follow_the_names() {
    for (name, family) in [
        ("openai", Some("openai")),
        ("cx/gpt-6.2-sol", Some("openai")),
        ("codex", Some("openai")),
        ("claude", Some("anthropic")),
        ("opencode-go/subq-savant", Some("subq")),
        ("mimo", Some("xiaomi")),
        ("gpt-oss-qwen", None),
        ("unknown", None),
    ] {
        assert_eq!(family_of(name).as_deref(), family, "{name}");
    }
}
