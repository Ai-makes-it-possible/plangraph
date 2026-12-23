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

/// Exercise replay parsing with timestamped, colorized forge output from an integration target.
pub(in crate::land) fn assert_libtest_replay() {
    let log = concat!(
        "job\tstep\t2026-12-15T11:08:00Z test module::red ... FAILED\n",
        "job\tstep\t2026-12-15T11:08:01Z test result: FAILED. 0 passed; 1 failed\n",
        "job\tstep\t2026-12-15T11:08:02Z \x1b[31merror\x1b[0m: test failed, to rerun pass `-p demo --test integration`\n",
    );
    assert_eq!(
        named(log),
        BTreeSet::from([Check::Rust("demo::integration module::red".into())])
    );
}

/// Keep the Windows job bound to its failed step even if other job steps passed.
pub(in crate::land) fn assert_windows_step() {
    let source = "jobs:\n  rust-windows:\n    steps:\n      - name: Setup contract\n        run: cargo test --locked -p demo --test setup\n";
    let row = serde_json::json!({"steps":[{"name":"Setup contract","conclusion":"failure"}]});
    assert_eq!(
        windows_job(source, "rust-windows", &row).unwrap(),
        BTreeSet::from([Check::Cargo(
            ["cargo", "test", "--locked", "-p", "demo", "--test", "setup"]
                .map(str::to_owned)
                .to_vec()
        )])
    );
}

/// The routed call's deadline holds every check's budget and one more for fetch and checkout.
#[test]
fn routed_windows_replay_budgets_every_check_and_the_routing() {
    let checks = BTreeSet::from(["one", "two"].map(|name| Check::Pytest(name.into())));
    let mut seen = None;
    let head = "a".repeat(40);
    route_to(
        "windows-host",
        Path::new("."),
        &head,
        &checks,
        |command, deadline| {
            seen = command
                .get_args()
                .next()
                .map(|verb| (verb.to_owned(), deadline));
            Ok(std::process::Output {
                status: Default::default(),
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        },
    )
    .unwrap();
    assert_eq!(seen, Some(("host-run".into(), BUDGET * 3)));
}
