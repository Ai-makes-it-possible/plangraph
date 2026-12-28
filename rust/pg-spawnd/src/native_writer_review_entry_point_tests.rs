use super::review_verdict;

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

/// A process remark may omit a citation. Findings disguised as remarks still fail.
#[test]
fn review_process_remarks_preserve_the_finding_citation_rule() {
    let paths = ["src/lib.rs".to_owned()];
    for (remark, verdict) in [
        ("PROCESS: writer notes were unreadable", "ACCEPT"),
        (
            "PROCESS: notes were unreadable at `src/lib.rs:3`",
            "no_verdict",
        ),
        ("PROCESS: src/lib.rs:3: check failed", "no_verdict"),
        ("PROCESS: /checkout/src/lib.rs:3 check failed", "no_verdict"),
        (
            "PROCESS: src/lib.rs:3 - process defect - ENTRY POINT src/main.rs:9",
            "ACCEPT",
        ),
        (
            "PROCESS: HIGH src/lib.rs:3 - broken - ENTRY POINT src/main.rs:9",
            "no_verdict",
        ),
        (
            "PROCESS: **NEW-REQ** src/lib.rs:3 - still broken - ENTRY POINT src/main.rs:9",
            "no_verdict",
        ),
    ] {
        let answer = format!("FILES READ: src/lib.rs\n{remark}\nVERDICT: ACCEPT\n");
        assert_eq!(
            review_verdict(&answer, "head", &paths)["verdict"],
            verdict,
            "{remark}"
        );
    }
}
