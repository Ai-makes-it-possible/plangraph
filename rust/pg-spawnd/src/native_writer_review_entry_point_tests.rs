use super::review_verdict;

/// A valid change request reaches finding grouping even outside the changed paths.
#[test]
fn alpha_regression_native_change_requests_can_cite_an_unchanged_caller() {
    let paths = ["src/lib.rs".to_owned()];
    for verdict in ["REQUEST_CHANGES", "REJECT"] {
        let text = format!("MED src/unchanged.rs:3 - broken - fix it - ENTRY POINT src/main.rs:9\nVERDICT: {verdict}\n");
        assert_eq!(
            review_verdict(&text, "head", &paths)["verdict"],
            "REQUEST_CHANGES"
        );
    }
}

#[test]
fn review_refuses_a_finding_missing_its_entry_point() {
    let paths = ["src/lib.rs".to_owned()];
    for finding in [
        "MED src/lib.rs:3 - broken - fix it",
        "1. **HIGH** src/lib.rs:3 - broken - fix it - ENTRY POINT src/main.rs:0",
        "NEW-REQ src/lib.rs:3 - incomplete proof - show it - ENTRY POINT none",
        "LOW src/lib.rs:3 - confusing - clarify - ENTRY POINT ../outside.rs:9",
    ] {
        let text = format!("{finding}\nVERDICT: REQUEST_CHANGES\n");
        assert_eq!(
            review_verdict(&text, "head", &paths)["reason"],
            "finding missing entry point"
        );
    }
    let cited = "MED src/lib.rs:3 - broken - fix it - ENTRY POINT `src/main.rs:9`\nVERDICT: REQUEST_CHANGES\n";
    assert_eq!(
        review_verdict(cited, "head", &paths)["verdict"],
        "REQUEST_CHANGES"
    );
    let examples =
        format!("```text\nHIGH example.rs:1 - fixture\n```\n> MED example.rs:2 - quoted\n{cited}");
    assert_eq!(
        review_verdict(&examples, "head", &paths)["verdict"],
        "REQUEST_CHANGES"
    );
}
