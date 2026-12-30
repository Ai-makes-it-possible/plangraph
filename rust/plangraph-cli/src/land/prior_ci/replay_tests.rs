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
        named(log).unwrap(),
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
        named(log).unwrap(),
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
        named(log).unwrap(),
        BTreeSet::from([Check::Rust("demo::integration module::red".into())])
    );
}

/// Keep the Windows job bound to its failed step even if other job steps passed. A test step has
/// no replay by exit status, and a step name the workflow uses twice names no step.
pub(in crate::land) fn assert_windows_step() {
    let step = "      - name: Setup contract\n        run: cargo check --locked -p demo\n";
    let source = format!("jobs:\n  rust-windows:\n    steps:\n{step}");
    let failed = "Setup contract";
    assert_eq!(
        windows_job(&source, "rust-windows", failed).unwrap(),
        Check::Cargo(
            ["cargo", "check", "--locked", "-p", "demo"]
                .map(str::to_owned)
                .to_vec()
        )
    );
    let tests = source.replace("cargo check", "cargo test");
    assert!(windows_job(&tests, "rust-windows", failed).is_err());
    let error = windows_job(&format!("{source}{step}"), "rust-windows", failed).unwrap_err();
    assert!(error.contains("ambiguous"), "{error}");
}

/// Exit status is not the proof of a named test: an ignored, skipped or missing test is no pass.
#[test]
fn only_a_reported_pass_proves_a_named_test() {
    let rust = Check::Rust("demo::setup one".into());
    let ran = "        PASS [   0.012s] demo::setup one\n";
    assert!(reported(&rust, "", ran));
    for silent in [
        "",
        "        SKIP [ 0.0s] demo::setup one\n",
        "test one ... ignored\n",
        "        BYPASS [ 0.0s] demo::setup one\n",
        "fixture printed PASS [ 0.0s] demo::setup one\n",
        "        PASS [ 0.0s] demo::other one\n",
        "        PASS [ 0.0s] demo::setup someone\n",
        "        PASS [ 0.0s] demo::setup one extra\n",
        "        FAIL [ 0.0s] demo::setup two\n  stdout ───\n        PASS [ 0.0s] demo::setup one\n────────────\n",
    ] {
        assert!(!reported(&rust, "", silent), "{silent}");
    }
    let pytest = Check::Pytest("a.py::b".into());
    assert!(reported(&pytest, "PASSED a.py::b\n", ""));
    for silent in ["", "SKIPPED [1] a.py:1: off\n", "PASSED a.py::bc\n"] {
        assert!(!reported(&pytest, silent, ""), "{silent}");
    }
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

/// Ordered Cargo runner records shared by parser and failed-step fixtures.
pub(in crate::land) const CARGO_LOGS: [&str; 6] = [
    r#"2026-12-30T11:57:41.6636063Z      Running tests/executable_fixtures.rs (rust/target/debug/build/pg-worker-core/abcdef/out/executable_fixtures-abcdef)
2026-12-30T11:57:41.6637191Z error: test failed, to rerun pass `-p pg-worker-core --test executable_fixtures`
2026-12-30T11:57:41.6657705Z test executable_fixtures_use_the_shared_writer ... FAILED
2026-12-30T11:57:41.6665054Z test result: FAILED. 17 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.48s
"#,
    r#"2026-12-30T12:40:29.0033302Z      Running tests/executable_fixtures.rs (rust/target/debug/build/pg-worker-core/abcdef/out/executable_fixtures-abcdef)
2026-12-30T12:40:29.3997665Z test executable_fixtures_use_the_shared_writer ... FAILED
2026-12-30T12:40:29.4002710Z test result: FAILED. 17 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.40s
2026-12-30T12:40:29.4003535Z error: test failed, to rerun pass `-p pg-worker-core --test executable_fixtures`
"#,
    r#"2026-12-30T08:39:40.1102717Z      Running tests/executable_fixtures.rs (rust/target/debug/build/pg-worker-core/abcdef/out/executable_fixtures-abcdef)
2026-12-30T08:39:40.1104209Z error: test failed, to rerun pass `-p pg-worker-core --test executable_fixtures`
2026-12-30T08:39:40.1118007Z test executable_fixtures_use_the_shared_writer ... FAILED
2026-12-30T08:39:40.1122508Z test result: FAILED. 17 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.49s
"#,
    r#"2026-12-30T08:59:22.0698301Z      Running tests/executable_fixtures.rs (rust/target/debug/build/pg-worker-core/abcdef/out/executable_fixtures-abcdef)
2026-12-30T08:59:22.3759234Z test executable_fixtures_use_the_shared_writer ... FAILED
2026-12-30T08:59:22.3761376Z test result: FAILED. 17 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.31s
2026-12-30T08:59:22.3762170Z error: test failed, to rerun pass `-p pg-worker-core --test executable_fixtures`
"#,
    r#"2026-12-30T09:47:58.1844165Z      Running tests/executable_fixtures.rs (rust/target/debug/build/pg-worker-core/abcdef/out/executable_fixtures-abcdef)
2026-12-30T09:47:58.1845072Z error: test failed, to rerun pass `-p pg-worker-core --test executable_fixtures`
2026-12-30T09:47:58.1851473Z test executable_fixtures_use_the_shared_writer ... FAILED
2026-12-30T09:47:58.1854595Z test result: FAILED. 17 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.37s
"#,
    r#"2026-12-30T09:59:47.9777329Z      Running tests/executable_fixtures.rs (rust/target/debug/build/pg-worker-core/abcdef/out/executable_fixtures-abcdef)
2026-12-30T09:59:48.4545927Z test executable_fixtures_use_the_shared_writer ... FAILED
2026-12-30T09:59:48.4551929Z test result: FAILED. 17 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.48s
2026-12-30T09:59:48.4552967Z error: test failed, to rerun pass `-p pg-worker-core --test executable_fixtures`
"#,
];

pub(in crate::land) const SHARED_WRITER: &str =
    "pg-worker-core::executable_fixtures executable_fixtures_use_the_shared_writer";

/// Each real ordering must independently produce the same exact Cargo selector.
#[test]
fn cargo_hints_bind_only_inside_one_target() {
    let expected = BTreeSet::from([Check::Rust(SHARED_WRITER.into())]);
    let mut wrong = Vec::new();
    for (index, log) in CARGO_LOGS.iter().enumerate() {
        let actual = named(log);
        if actual.as_ref() != Ok(&expected) {
            wrong.push((index, actual));
        }
    }
    assert!(
        wrong.is_empty(),
        "wrong selections (zero-based fixture index): {wrong:?}"
    );
    let lines: Vec<_> = CARGO_LOGS[0].lines().collect();
    let mut framed: String = [lines[0], lines[2], lines[1], lines[3]]
        .into_iter()
        .map(|line| format!("Docs job\tRust step\t{line}\n"))
        .collect();
    framed = framed.replace("error:", "\x1b[31merror\x1b[0m:");
    assert_eq!(named(&framed).unwrap(), expected);
}

/// Completed binaries and their Cargo target list agree within one invocation.
#[test]
fn replay_accepts_multiple_independently_bound_targets() {
    let another = CARGO_LOGS[1].replace("executable_fixtures", "other");
    let listing = concat!(
        "error: 2 targets failed:\n",
        "    `-p pg-worker-core --test executable_fixtures`\n",
        "    `-p pg-worker-core --test other`\n",
    );
    let expected = BTreeSet::from([
        Check::Rust(SHARED_WRITER.into()),
        Check::Rust(SHARED_WRITER.replace("executable_fixtures", "other")),
    ]);
    assert_eq!(
        named(&format!("{}{another}{listing}", CARGO_LOGS[0])).unwrap(),
        expected
    );
    assert_eq!(
        named(&format!(
            "{}    Finished `test` profile\n{another}",
            CARGO_LOGS[0]
        ))
        .unwrap(),
        expected
    );
}

/// Pytest's short summary can name a case while captured stdout contributes no selectors.
#[test]
fn pytest_summary_excludes_captured_output() {
    let log = concat!(
        "----------------------------- Captured stdout call -----------------------------\n",
        "FAILED tests/test_child.py::case - nested\n",
        "        FAIL [ 0.12s] demo::child case\n",
        "=========================== short test summary info ===========================\n",
        "FAILED tests/test_parent.py::case[param] - outer\n",
    );
    assert_eq!(
        named(log).unwrap(),
        BTreeSet::from([Check::Pytest("tests/test_parent.py::case[param]".into())])
    );
}

/// Give the actual command builder a local package without invoking Cargo.
pub(in crate::land) fn fixture_manifest(directory: &Path, package: &str) {
    let rust = directory.join("rust");
    std::fs::create_dir(&rust).unwrap();
    std::fs::write(
        rust.join("Cargo.toml"),
        format!("[package]\nname = \"{package}\"\n"),
    )
    .unwrap();
}

/// Inject an offline child status and stderr after the actual nextest filter is built.
pub(in crate::land) fn fixture_execute(
    directory: &Path,
    checks: BTreeSet<Check>,
    mut result: impl FnMut(&mut Command, &str) -> (i32, String),
) -> Result<(), String> {
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    #[cfg(windows)]
    use std::os::windows::process::ExitStatusExt;
    execute(
        directory,
        checks,
        &|| panic!("Rust fixtures do not launch Python"),
        |command, budget| {
            assert_eq!(budget, BUDGET);
            assert_eq!(command.get_program(), "cargo");
            let filter = command
                .get_args()
                .last()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            assert!(filter.starts_with("binary_id(="), "{filter}");
            let (code, stderr) = result(command, &filter);
            #[cfg(unix)]
            let status = std::process::ExitStatus::from_raw(code << 8);
            #[cfg(windows)]
            let status = std::process::ExitStatus::from_raw(code.try_into().unwrap());
            Ok(std::process::Output {
                status,
                stdout: Vec::new(),
                stderr: stderr.into_bytes(),
            })
        },
    )
}
