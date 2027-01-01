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
        "Open questions for\n<https://example.invalid>\n--------------\n\nWhich host?",
        "## Open questions\n\n- ### Which host?",
        "## Open questions\n\n- Which host?\n  -----------",
        "## Examples\n\n- ## Open questions\n  Which host?\n\nSee the rollout notes.",
        "## Open questions\n\n- None.\n  =====\n\nWhich host?",
        "## Examples\n\n- ## Open questions\n  None.\nWhich host?",
        "## Examples\n\n- ## Open questions\n  Which host?\n- Rollout is ready.",
    ] {
        let tick = trial_with_landed_body(body);
        assert_eq!(tick["trial_reason"], "waits_for_owner", "{body}: {tick}");
        assert!(tick["waiting_pick"].is_null(), "{body}: {tick}");
    }
}

/// Keep an eligible pick when prose or a closed comment precedes a fenced example.
#[test]
fn trial_preserves_fenced_examples_after_prose_and_html() {
    for prefix in [
        "<https://example.invalid>",
        "<fixture@example.invalid>",
        "<https://example.invalid> is the fixture URL.",
        "< 10 ms is the target.",
        "<!-- Closed example comment. -->",
    ] {
        let tick = trial_with_landed_body(&format!(
            "## Examples\n\n{prefix}\n\n```markdown\n\nOpen questions\n--------------\nWhich host?\n```"
        ));
        assert!(tick["waiting_pick"]["id"].is_string(), "{prefix}: {tick}");
    }
}

/// A resolved question heading inside a list item is not one plain `none` section: hold.
#[test]
fn trial_holds_a_resolved_question_heading_inside_a_list_item() {
    for body in [
        "## Examples\n\n- ## Open questions\n  None.\n\nSee the rollout notes.",
        "## Examples\n\n- Open questions\n  --------------\n  None.\n\nSee the rollout notes.",
        "## Examples\n\n- Open questions\n  --------------\n  None.\n- Rollout is ready.",
    ] {
        let tick = trial_with_landed_body(body);
        assert_eq!(tick["trial_reason"], "waits_for_owner", "{body}: {tick}");
        assert!(tick["waiting_pick"].is_null(), "{body}: {tick}");
    }
}

/// A question section with anything beside one `none` line holds, blocks or not.
#[test]
fn trial_holds_resolved_questions_with_markdown_blocks() {
    for body in [
        "## Open questions\n\n[rollout]: /rollout\n---\n\nNone.",
        "## Open questions\n\n-\n  ### Retry policy\n  None.",
    ] {
        let tick = trial_with_landed_body(body);
        assert_eq!(tick["trial_reason"], "waits_for_owner", "{body}: {tick}");
        assert!(tick["waiting_pick"].is_null(), "{body}: {tick}");
    }
}

/// A section that is exactly one `none` line passes, with prose in the next section.
#[test]
fn trial_keeps_a_plainly_none_question_section() {
    let body = "## Open questions\n\n- None.\n\n## Result\n\nRollout is ready.";
    let tick = trial_with_landed_body(body);
    assert!(tick["waiting_pick"]["id"].is_string(), "{body}: {tick}");
}

#[test]
fn trial_regression_reference_and_rule() {
    let body = "## Open questions\n\n[rollout]: /rollout\n---\n\nWhich host?";
    let tick = trial_with_landed_body(body);
    assert_eq!(tick["trial_reason"], "waits_for_owner", "{body}: {tick}");
    assert!(tick["waiting_pick"].is_null(), "{body}: {tick}");
}

#[test]
fn trial_regression_hash_number_paragraph() {
    let body = "## Examples\n\n- #12 documents the example\ncontinued\n\n  ~~~\n  sample\n## Open questions\n\nWhich host?";
    let tick = trial_with_landed_body(body);
    assert_eq!(tick["trial_reason"], "waits_for_owner", "{body}: {tick}");
    assert!(tick["waiting_pick"].is_null(), "{body}: {tick}");
}

#[test]
fn trial_regression_indented_continuation() {
    let body = "## Examples\n\n- Example\n      Still the same paragraph.\ncontinued\n\n  ~~~\n  sample\n## Open questions\n\nWhich host?";
    let tick = trial_with_landed_body(body);
    assert_eq!(tick["trial_reason"], "waits_for_owner", "{body}: {tick}");
    assert!(tick["waiting_pick"].is_null(), "{body}: {tick}");
}

#[test]
fn trial_regression_resolved_sibling() {
    let body = "## Examples\n\n- ## Open questions\n  None.\n- Rollout is ready.";
    let tick = trial_with_landed_body(body);
    assert_eq!(tick["trial_reason"], "waits_for_owner", "{body}: {tick}");
    assert!(tick["waiting_pick"].is_null(), "{body}: {tick}");
}

/// Keep list fences scoped when an ordinal continues the bullet paragraph.
#[test]
fn trial_preserves_ordered_lazy_list_fence_scope() {
    for marker in ["2.", "9."] {
        let prefix = format!("## Examples\n\n- Example\n{marker} continued\n\n  ~~~\n");
        let tick = trial_with_landed_body(&format!(
            "{prefix}  sample\n## Open questions\n\nWhich host?"
        ));
        assert_eq!(tick["trial_reason"], "waits_for_owner", "{marker}: {tick}");
        assert!(tick["waiting_pick"].is_null(), "{marker}: {tick}");

        let none = "  sample\n## Open questions\n\nNone.\n\n## Result\n\nRollout is ready.";
        let tick = trial_with_landed_body(&format!("{prefix}{none}"));
        assert!(tick["waiting_pick"]["id"].is_string(), "{marker}: {tick}");
        let indented = "  ## Open questions\n  Which fixture?\n  ~~~";
        let tick = trial_with_landed_body(&format!("{prefix}{indented}"));
        assert_eq!(tick["trial_reason"], "waits_for_owner", "{marker}: {tick}");
    }
}

/// Hold every question section the plain line reading sees unless a closed top fence hides it.
#[test]
fn trial_holds_questions_the_block_parser_could_drop() {
    for body in [
        "## Open questions\n\nWhich host?\n---",
        "## Open questions\n\nWhich host?\n===",
        "## Examples\n\n- Example\n\n  ## Open questions\n\n- Which host?",
        "## Examples\n\n1. Example\n\n   ## Open questions\n\n2. Which host?",
        "## Examples\n\n- Example\n\n  ## Open questions\n\nWhich host?",
        "## Examples\n\n```\n```\n```\n## Open questions\n\nWhich host?",
        "## Examples\n\n````\n```\n````\n```\n## Open questions\n\nWhich host?",
        "## Examples\n\n<!--\n## Open questions\n\nWhich host?",
        "## Examples\n\n</details>\n## Open questions\n\nWhich host?",
        "## Open questions\n\n[rollout]: undecided",
        "## Open questions\n\nNone.\n### Rollout\nWhich host?",
        "## Open questions\n\nNone.\n#12 is not settled.",
        "- ```\n  ## Open questions\n\n  Which host?",
        "## Examples\n\n- Example\n10. continued\n\n  ~~~\n  sample\n## Open questions\n\nWhich host?",
        "## Examples\n\n- Example\n2) continued\n\n  ~~~\n  sample\n## Open questions\n\nWhich host?",
    ] {
        let tick = trial_with_landed_body(body);
        assert_eq!(tick["trial_reason"], "waits_for_owner", "{body}: {tick}");
        assert!(tick["waiting_pick"].is_null(), "{body}: {tick}");
    }
}
