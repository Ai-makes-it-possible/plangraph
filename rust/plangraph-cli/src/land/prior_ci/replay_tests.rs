use super::*;

/// One affected-worker Cargo hint must replay all failures, including the timed-out case.
#[test]
fn affected_worker_replays_every_failed_case_from_one_target() {
    let log = concat!(
        "worker test timed out after 333.125s: process_crash-123abc::tests::slow (deadline 333s)\n",
        "test tests::slow ... FAILED\n",
        "test tests::red ... FAILED\n",
        "test tests::green ... ok\n",
        "test result: FAILED. 1 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out\n",
        "error: test failed, to rerun pass `-p pg-worker --test process_crash`\n",
        "error: 1 target failed:\n    `-p pg-worker --test process_crash`\n",
    );
    assert_eq!(
        named(log),
        BTreeSet::from([
            Check::Rust("pg-worker::process_crash tests::red".into()),
            Check::Rust("pg-worker::process_crash tests::slow".into()),
        ])
    );
}

/// Truncated nextest logs include the forge job and step prefix.
#[test]
fn nextest_replay_parses_failed_step_log_prefix() {
    let log = "Rust worker\tNextest\t2026-12-15T11:08:00Z \x1b[31mFAIL\x1b[0m [  0.012s] pg-worker::lease worker::holds_lease\n";
    assert_eq!(
        named(log),
        BTreeSet::from([Check::Rust("pg-worker::lease worker::holds_lease".into())])
    );
}

/// Two checks that each fit their budget must not time each other out on the routed host.
#[test]
fn routed_windows_replay_budgets_every_check() {
    assert_eq!(routed_budget(2), BUDGET * 2);
}
