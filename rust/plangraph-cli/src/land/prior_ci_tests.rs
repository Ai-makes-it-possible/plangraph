use super::*;

/// A passing replay for one candidate cannot admit its sibling or a later attempt.
#[test]
fn fast_checks_require_an_exact_head_receipt_for_the_prior_red() {
    let expected = Receipt {
        branch: "beta".into(),
        head: "a".repeat(40),
        failed_head: "c".repeat(40),
        run: 10,
        attempt: 1,
        jobs: vec![55],
    };
    let mut stale = expected.clone();
    stale.head = "b".repeat(40);
    assert!(require_receipt(&expected, Some(&expected)).is_ok());
    assert!(require_receipt(&expected, Some(&stale)).is_err());
    assert!(require_receipt(&expected, None).is_err());
    stale = expected.clone();
    stale.attempt += 1;
    assert!(require_receipt(&expected, Some(&stale)).is_err());
}

/// Cargo's failure trailer binds a libtest case to its package and integration target.
#[test]
fn fast_checks_prior_red_parses_exact_libtest_target() {
    replay::assert_libtest_replay();
}

/// Failed Windows compile steps carry their original Cargo argv for native execution.
#[test]
fn fast_checks_prior_red_selects_the_failed_windows_step() {
    replay::assert_windows_step();
}
