use super::*;

/// Preserve final eligible verdicts, Python line numbers and the offline family floor.
#[test]
fn offline_coverage_and_verdict_match_legacy_profiles() {
    for (text, expected) in [
        ("", None),
        ("VERDICT: ACCEPT", Some((Some(true), 0))),
        ("Verdict approve!", Some((Some(true), 0))),
        ("# **Verdict**: _GO_", Some((Some(true), 0))),
        ("    verdict PASS", Some((Some(true), 0))),
        ("VERDİCT: ACCEPT", Some((Some(true), 0))),
        ("VERDICT: NONSENSE", Some((None, 0))),
        ("VERDICT: acceptable", Some((None, 0))),
        ("VERDICT: PASS? commentary", Some((None, 0))),
        ("VERDICT: ACCEPT | FIX", Some((None, 0))),
        ("VERDICT: ACCEPT / FIX", Some((None, 0))),
        ("VERDICT: ACCEPT /FIX", Some((None, 0))),
        ("VERDICT: ACCEPT! /FIX", Some((Some(true), 0))),
        ("VERDICT: REQUEST_CHANGES", Some((Some(false), 0))),
        ("VERDICT request-changes.", Some((Some(false), 0))),
        ("VERDICT: NO GO", Some((Some(false), 0))),
        ("VERDICT: NO-GO", Some((Some(false), 0))),
        ("VERDICT: NO\u{1f}GO", Some((Some(false), 0))),
        ("VERDICT: FIX (LOW: a)", Some((Some(true), 0))),
        ("VERDICT: Change — NIT ONLY: a", Some((Some(true), 0))),
        ("VERDICT: changes LOW: x **MED**: y", Some((Some(false), 0))),
        ("VERDICT: FIX LOW: x HIGH - y", Some((Some(false), 0))),
        ("VERDICT: FIX LOW: x _Medium_ (b)", Some((Some(false), 0))),
        ("VERDICT: FIX LOW: x HIGH-y", Some((Some(true), 0))),
        ("VERDICT: REQUEST_CHANGES (LOW: a)", Some((Some(false), 0))),
        ("VERDICT: HALT (LOW: a)", Some((Some(false), 0))),
        ("VERDICT: REJECT (LOW: a)", Some((Some(false), 0))),
        ("VERDICT: PASS\nVERDICT: REJECT", Some((Some(false), 1))),
        ("VERDICT: PASS\nVERDICT: acceptable", Some((None, 1))),
        ("VERDICT: PASS\nVERDICT PASS because", Some((Some(true), 0))),
        ("VERDICT: PASS\n > VERDICT: REJECT", Some((Some(true), 0))),
        (
            "VERDICT: PASS\n\u{1f}> VERDICT: REJECT",
            Some((Some(true), 0)),
        ),
        ("~~~\nVERDICT: PASS\n~~~", None),
        (
            " ````yaml\n```\nVERDICT: REJECT\n```` \t\nVERDICT: GO",
            Some((Some(true), 4)),
        ),
        ("    ```\nVERDICT: GO", Some((Some(true), 1))),
        (
            "example\r\ntext\u{85}more\u{2028}VERDICT: PASS\x0b",
            Some((Some(true), 3)),
        ),
    ] {
        let actual = parse_verdict(text).map(|verdict| (verdict.accepted, verdict.line));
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
