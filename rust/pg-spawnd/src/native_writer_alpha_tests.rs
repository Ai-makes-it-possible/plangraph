use super::*;

/// A seat without test evidence leaves one setup gap and keeps the terminal head local.
#[test]
fn native_writer_keeps_the_head_local_after_one_review_test_gap() {
    let mut driver = Fake {
        review_test_gap: true,
        ..fake()
    };
    let record = run(&mut driver, json!({}), "brief");
    assert_eq!(driver.reviews.len(), 1);
    assert_eq!(record["exit_code"], 4, "{record}");
    assert_eq!(record["result"], "BLOCKED", "{record}");
    assert_eq!(record["terminal_outcome"], "review_setup_gap");
    assert_eq!(
        record["reason"],
        "review_setup_gap: review_tests_unavailable on final-head"
    );
    assert_eq!(record["final_head"], "final-head");
    assert!(record["alpha"].is_null());
    assert!(driver.pushed.is_empty());
}

/// The default pair stops on a missing test vote and retries an ordinary missing verdict.
#[test]
fn native_writer_handles_the_default_review_pairs_missing_vote() {
    for (reason, attempts, outcome) in [
        ("review_tests_unavailable", 1, "review_setup_gap"),
        ("weak_verdict", REVIEW_TRIES, "weak_verdict"),
    ] {
        let mut driver = Fake {
            group_review_reason: Some(reason),
            ..fake()
        };
        let record = run(&mut driver, json!({}), "brief");
        assert_eq!(driver.reviews.len(), attempts, "{record}");
        assert!(
            record["reason"].as_str().unwrap().starts_with(outcome),
            "{record}"
        );
        assert_eq!(
            record["terminal_outcome"] == "review_setup_gap",
            attempts == 1
        );
        assert!(record["alpha"].is_null());
        assert!(driver.pushed.is_empty());
    }
}

#[test]
/// Record the observed terminal head for reviewed, unreviewed, and failed runs.
fn writer_launch_policy_retains_terminal_heads_without_alpha_publication() {
    let heads = [
        (json!({"final_head": "writer"}), Ok(0), 0),
        (json!({}), Ok(0), 7),
        (json!({}), Err((7, "failed after commit".into())), 7),
    ]
    .map(|(mut record, result, expected_exit)| {
        let mut driver = Fake {
            head_script: vec!["writer"],
            ..Default::default()
        };
        record["admitted_base_sha"] = json!("base");
        let mut record = finish(&mut driver, record, result);
        assert_eq!(record["exit_code"], expected_exit);
        assert!(record["alpha"].is_null());
        record["final_head"].take()
    });
    assert_eq!(
        heads,
        ["writer", "writer", "writer"].map(|head| json!(head))
    );
}
