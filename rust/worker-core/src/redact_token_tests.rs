use super::*;

#[test]
fn assignment_rules_and_nested_scan_share_one_name_pattern() {
    for name in [
        "PASSWORD",
        "API_KEY",
        "ApiKey",
        "token",
        "Secret",
        "passwd",
        "ACCESS_KEY",
        "PRIVATE_KEY",
        "credential",
        "my_secret_1",
        "KEYS",
        "monkey",
        "plain_name",
    ] {
        let text = format!("{name} = value");
        let rule = assignment_patterns()
            .iter()
            .any(|rule| regex::Regex::new(rule).unwrap().is_match(&text));
        assert_eq!(rule, has_nested_assignment(&text), "{name}");
    }
    assert!(assignment_patterns()
        .iter()
        .all(|rule| rule.contains(CREDENTIAL_NAME)));
}

#[test]
fn dense_single_line_assignments_stay_linear() {
    let plain = "TOKEN='a' ".repeat(100_000);
    let nested = format!(
        "TOKEN=f({}{}",
        "TOKEN=f(".repeat(50_000),
        ")".repeat(50_000)
    );
    for input in [&plain, &nested] {
        for source in [false, true] {
            let start = std::time::Instant::now();
            let out = if source {
                crate::redact::redact_source(input)
            } else {
                crate::redact::redact(input)
            };
            assert!(
                start.elapsed().as_secs() < 3,
                "{}",
                start.elapsed().as_secs()
            );
            assert!(out.contains("[REDACTED]"));
        }
    }
}

#[test]
fn computed_values_are_single_literal_free_expressions() {
    for yes in [
        "tuple(sorted((left, right)))",
        "(scope, name)",
        "[]",
        "{}",
        "vault[name]",
        "a.b(c).d(e)",
        "f (a)",
        "{a: b}",
        "[1].b()",
        "None",
        "\"[REDACTED]\"",
    ] {
        assert!(is_computed(yes), "{yes}");
    }
    for no in [
        "load(x) + literal",
        "get_secret() or x",
        "foo(bar",
        "foo)",
        "x{y}",
        "f(a){b}",
        "[a]{b}",
        "x",
        "123",
        "\"x\"",
        "os.environ[\"X\"]",
        "",
    ] {
        assert!(!is_computed(no), "{no}");
    }
}

#[test]
fn wrapped_xox_underscore_is_redacted() {
    let prefix = ["xo", "xb-"].concat();
    let plain = format!("{prefix}ab_cd_ef_gh; retained");
    assert_eq!(crate::redact::redact(&plain), "[REDACTED]; retained");
    for newline in ["\n", "\r\n"] {
        let input = format!("{prefix}ab_{newline}cd_ef_gh; retained");
        assert_eq!(crate::redact::redact(&input), "[REDACTED]; retained");
    }
}

#[test]
fn every_family_floor_and_allowed_body_match_wrapped_and_plain() {
    let families = [
        (0, "s", "k-"),
        (0, "xs", "k-"),
        (1, "gh", "p_"),
        (1, "gh", "o_"),
        (1, "gh", "u_"),
        (1, "gh", "s_"),
        (1, "gh", "r_"),
        (2, "github", "_pat_"),
        (3, "xo", "xa-"),
        (3, "xo", "xb-"),
        (3, "xo", "xp-"),
        (3, "xo", "xr-"),
        (3, "xo", "xs-"),
        (4, "AK", "IA"),
        (5, "AI", "za"),
        (6, "sk", "_live_"),
        (6, "sk", "_test_"),
        (6, "rk", "_live_"),
        (6, "rk", "_test_"),
    ];
    for (index, left, right) in families {
        let spec = &SPECS[index];
        let prefix = [left, right].concat();
        for len in [spec.floor - 1, spec.floor] {
            let alphabet = regex::Regex::new(&format!("^{}$", spec.body)).unwrap();
            let chars: Vec<char> = "A_-9"
                .chars()
                .filter(|c| alphabet.is_match(&c.to_string()))
                .collect();
            let body: String = chars.iter().cycle().take(len).collect();
            for newline in ["\n", "\r\n"] {
                let input = format!("{prefix}{newline}{body}; retained");
                let expected = if len == spec.floor {
                    "[REDACTED]; retained"
                } else {
                    &input
                };
                assert_eq!(crate::redact::redact(&input), expected, "family {index}");
                assert_eq!(
                    crate::redact::redact_source(&input),
                    expected,
                    "family {index}"
                );
            }
            let input = format!("{prefix}{body}; retained");
            let expected = if len == spec.floor {
                "[REDACTED]; retained"
            } else {
                &input
            };
            assert_eq!(crate::redact::redact(&input), expected, "family {index}");
            assert_eq!(
                crate::redact::redact_source(&input),
                expected,
                "family {index}"
            );
        }
    }
}

/// Require the GitHub token prefix in the production policy.
#[test]
fn github_token_prefix_is_present() {
    assert!(SPECS.iter().any(|spec| spec.prefix == "gh[pousr]_"));
}

/// Check the lookup with the GitHub family at a different index.
#[test]
fn github_token_floor_survives_reordered_specs() {
    let mut reordered = SPECS.to_vec();
    reordered.swap(0, 1);
    assert_eq!(
        github_token_body_floor(&reordered),
        Some(crate::GITHUB_TOKEN_BODY_FLOOR)
    );
    let without_github: Vec<_> = reordered
        .into_iter()
        .filter(|spec| spec.prefix != "gh[pousr]_")
        .collect();
    assert_eq!(github_token_body_floor(&without_github), None);
}
