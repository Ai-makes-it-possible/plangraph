use super::*;

/// Preserve final eligible verdicts, Python line numbers and the offline family floor.
#[test]
fn offline_coverage_and_verdict_match_legacy_profiles() {
    for (text, expected) in [
        ("", None),
        ("VERDICT: ACCEPT", Some((true, 0))),
        ("Verdict approve!", Some((true, 0))),
        ("# **Verdict**: _GO_", Some((true, 0))),
        ("    verdict PASS", Some((true, 0))),
        ("VERDİCT: ACCEPT", Some((true, 0))),
        ("VERDICT: NONSENSE", Some((false, 0))),
        ("VERDICT: acceptable", Some((false, 0))),
        ("VERDICT: PASS? commentary", Some((false, 0))),
        ("VERDICT: ACCEPT | FIX", Some((false, 0))),
        ("VERDICT: ACCEPT / FIX", Some((false, 0))),
        ("VERDICT: ACCEPT /FIX", Some((false, 0))),
        ("VERDICT: ACCEPT! /FIX", Some((true, 0))),
        ("VERDICT: REQUEST_CHANGES", Some((false, 0))),
        ("VERDICT request-changes.", Some((false, 0))),
        ("VERDICT: NO GO", Some((false, 0))),
        ("VERDICT: NO-GO", Some((false, 0))),
        ("VERDICT: NO\u{1f}GO", Some((false, 0))),
        ("VERDICT: FIX (LOW: a)", Some((true, 0))),
        ("VERDICT: Change — NIT ONLY: a", Some((true, 0))),
        ("VERDICT: changes LOW: x **MED**: y", Some((false, 0))),
        ("VERDICT: FIX LOW: x HIGH - y", Some((false, 0))),
        ("VERDICT: FIX LOW: x _Medium_ (b)", Some((false, 0))),
        ("VERDICT: FIX LOW: x HIGH-y", Some((true, 0))),
        ("VERDICT: REQUEST_CHANGES (LOW: a)", Some((false, 0))),
        ("VERDICT: HALT (LOW: a)", Some((false, 0))),
        ("VERDICT: REJECT (LOW: a)", Some((false, 0))),
        ("VERDICT: PASS\nVERDICT: REJECT", Some((false, 1))),
        ("VERDICT: PASS\nVERDICT: acceptable", Some((false, 1))),
        ("VERDICT: PASS\nVERDICT PASS because", Some((true, 0))),
        ("VERDICT: PASS\n > VERDICT: REJECT", Some((true, 0))),
        ("VERDICT: PASS\n\u{1f}> VERDICT: REJECT", Some((true, 0))),
        ("~~~\nVERDICT: PASS\n~~~", None),
        (
            " ````yaml\n```\nVERDICT: REJECT\n```` \t\nVERDICT: GO",
            Some((true, 4)),
        ),
        ("    ```\nVERDICT: GO", Some((true, 1))),
        (
            "example\r\ntext\u{85}more\u{2028}VERDICT: PASS\x0b",
            Some((true, 3)),
        ),
    ] {
        let actual = parse_verdict(text).map(|verdict| (verdict.accepts(), verdict.line));
        assert_eq!(actual, expected, "{text:?}");
    }

    for family in [
        "openai",
        "xiaomi",
        "meta",
        "deepseek",
        "alibaba",
        "google",
        "anthropic",
        "zhipu",
        "nvidia",
        "xai",
        "subq",
    ] {
        assert!(is_canonical_family(family), "{family}");
    }
    for family in ["OpenAI", " unknown", "claude", "anthropic ", "UNKNOWN", ""] {
        assert!(!is_canonical_family(family), "{family:?}");
    }
    assert!(coverage(&["openai"], &["xiaomi"], 1, false).is_empty());
    assert_eq!(coverage(&["openai"], &[" openai "], 1, false), ["openai"]);
    assert_eq!(
        coverage(
            &["zhipu", " OPENAI ", "zhipu", ""],
            &["anthropic", "ANTHROPIC"],
            2,
            false
        ),
        ["openai", "zhipu"]
    );
    assert_eq!(
        coverage(&["openai", "anthropic"], &["anthropic", "openai"], 1, true),
        ["openai"]
    );
    assert!(coverage(&["openai"], &["anthropic", "xiaomi"], 2, true).is_empty());
}
