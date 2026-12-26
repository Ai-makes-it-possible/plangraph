use super::*;

/// A seat without test evidence leaves one setup gap and sends the terminal head to intake.
#[test]
fn native_writer_publishes_the_head_after_one_review_test_gap() {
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
    assert_eq!(driver.alpha_heads, ["final-head"]);
    assert_eq!(record["alpha"]["writer"], "final-head");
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
        assert_eq!(driver.alpha_heads, ["final-head"]);
    }
}

#[test]
fn native_writer_collects_a_committed_head_on_success_and_failure() {
    for (result, expected_exit) in [(Ok(0), 0), (Err((7, "failed after commit".into())), 7)] {
        let mut driver = Fake {
            head_script: vec!["writer"],
            ..Default::default()
        };
        let record = finish(
            &mut driver,
            json!({"admitted_base_sha": "base", "final_head": "writer"}),
            result,
        );
        assert_eq!(record["exit_code"], expected_exit);
        assert_eq!(driver.alpha_heads, ["writer"]);
        assert_eq!(record["alpha"]["writer"], "writer");
    }
}
