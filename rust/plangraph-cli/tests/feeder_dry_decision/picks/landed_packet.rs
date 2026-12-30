use super::trial_with_landed_body;

/// Hold questions in tables and lists through the timer's landed-packet gate.
#[test]
fn trial_holds_questions_in_tables_and_lists() {
    for body in [
        "## Open questions\n\n| Question | Answer |\n| --- | --- |\n| Which host? | Pending |\n---",
        "## Open questions\n\nQuestion | Answer\n:--- | ---:\nWhich host? | Pending\n---",
        "## Examples\n\n- Example\ncontinued\n\n  ~~~\n  sample\n## Open questions\n\nWhich host?",
        "## Examples\n\n- <https://example.invalid>\ncontinued\n\n  ~~~\n  sample\n## Open questions\n\nWhich host?",
        "## Examples\n\n- <fixture@example.invalid>\ncontinued\n\n  ~~~\n  sample\n## Open questions\n\nWhich host?",
        "## Open questions\n\n- ### Which host?",
        "## Open questions\n\n- Which host?\n  -----------",
        "## Examples\n\n- ## Open questions\n  Which host?\n\nSee the rollout notes.",
        "## Open questions\n\n- None.\n  =====\n\nWhich host?",
        "## Examples\n\n- ## Open questions\n  None.\nWhich host?",
    ] {
        let tick = trial_with_landed_body(body);
        assert_eq!(tick["trial_reason"], "waits_for_owner", "{body}: {tick}");
        assert!(tick["waiting_pick"].is_null(), "{body}: {tick}");
    }
}

/// Keep an eligible pick when an autolink precedes a fenced Markdown example.
#[test]
fn trial_preserves_a_fenced_example_after_an_autolink() {
    for link in [
        "<https://example.invalid>",
        "<fixture@example.invalid>",
        "<https://example.invalid> is the fixture URL.",
    ] {
        let tick = trial_with_landed_body(&format!(
            "## Examples\n\n{link}\n\n```markdown\n\nOpen questions\n--------------\nWhich host?\n```"
        ));
        assert!(tick["waiting_pick"]["id"].is_string(), "{link}: {tick}");
    }
}

/// Publish a pick when prose follows a resolved question in a finished list item.
#[test]
fn trial_ends_resolved_question_heading_with_its_list_item() {
    for body in [
        "## Examples\n\n- ## Open questions\n  None.\n\nSee the rollout notes.",
        "## Examples\n\n- Open questions\n  --------------\n  None.\n\nSee the rollout notes.",
    ] {
        let tick = trial_with_landed_body(body);
        assert!(tick["waiting_pick"]["id"].is_string(), "{body}: {tick}");
    }
}
