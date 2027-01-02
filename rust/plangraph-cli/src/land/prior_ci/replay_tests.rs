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

/// Keep the Windows job bound to its failed step even if other job steps passed. A test step has
/// no replay by exit status, and a step name the workflow uses twice names no step.
pub(in crate::land) fn assert_windows_step() {
    let step = "      - name: Setup contract\n        run: cargo check --locked -p demo\n";
    let source = format!("jobs:\n  rust-windows:\n    steps:\n{step}");
    let row = serde_json::json!({"steps":[{"name":"Setup contract","conclusion":"failure"}]});
    assert_eq!(
        windows_job(&source, "rust-windows", &row).unwrap(),
        BTreeSet::from([Check::Cargo(
            ["cargo", "check", "--locked", "-p", "demo"]
                .map(str::to_owned)
                .to_vec()
        )])
    );
    let tests = source.replace("cargo check", "cargo test");
    assert!(windows_job(&tests, "rust-windows", &row).is_err());
    let error = windows_job(&format!("{source}{step}"), "rust-windows", &row).unwrap_err();
    assert!(error.contains("ambiguous"), "{error}");
}

/// Exit status is not the proof of a named test: an ignored, skipped or missing test is no pass.
#[test]
fn only_a_reported_pass_proves_a_named_test() {
    let rust = Check::Rust("demo::setup one".into());
    let ran = "        PASS [   0.012s] demo::setup one\n";
    assert!(reported(&rust, "", ran));
    for silent in ["", "        SKIP [ 0.0s] demo::setup one\n"] {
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

const STEP: &str = "Affected Rust tests";

/// The output of one step as the forge prints it: every line carries its job and step.
pub(in crate::land) fn in_step(log: &str, step: &str) -> String {
    log.lines()
        .map(|line| format!("Rust workspace\t{step}\t{line}\n"))
        .collect()
}

fn sel(log: &str) -> BTreeSet<Check> {
    select_in(log, STEP)
}

const CASE: &str = "pg-worker-core::executable_fixtures executable_fixtures_use_the_shared_writer";
const HINT_PREFIX: &str = "error: test failed, to rerun pass ";
const HINT: &str =
    "error: test failed, to rerun pass `-p pg-worker-core --test executable_fixtures`";

/// The six recorded failed-step logs: a docs job reads the hint first, a Linux job last.
pub(in crate::land) const RECORDED: [(&str, bool); 6] = [
    (include_str!("fixtures/job-163240510250.log"), true),
    (include_str!("fixtures/job-163240510373.log"), false),
    (include_str!("fixtures/job-163124946076.log"), true),
    (include_str!("fixtures/job-163124946077.log"), false),
    (include_str!("fixtures/job-163170388548.log"), true),
    (include_str!("fixtures/job-163170388815.log"), false),
];

/// A hint that precedes its failed group binds to it in every recorded log, whatever the forge
/// prefix or color, and one target's hint never binds to the group of another.
#[test]
fn cargo_hints_bind_only_inside_one_target() {
    let expected = BTreeSet::from([Check::Rust(CASE.into())]);
    for (log, early) in RECORDED {
        // the general reader alone names the late hint only
        assert_eq!(named(log).is_empty(), early, "{log}");
        assert_eq!(sel(log), expected, "{log}");
        let colored = log.replace("error:", "\x1b[31merror\x1b[0m:");
        assert_eq!(sel(&colored), expected, "{colored}");
        if early {
            // output of another step, or of no step, is no evidence for this one
            assert!(
                select(&in_step(log, "Other step"), STEP).is_empty(),
                "{log}"
            );
            assert!(select(log, STEP).is_empty(), "{log}");
        }
    }
    // the whole job log: a tolerated failure and a `cargo run` in other steps do not matter
    let early = RECORDED[0].0;
    let job = format!(
        "{}{}{}{}",
        in_step(
            "error[E0432]: tolerated\nerror: could not compile `x` (lib)\n",
            "Build"
        ),
        in_step(early, STEP),
        in_step(
            "     Running `rust/target/debug/pg-policy --check`\n",
            "Guard"
        ),
        in_step(
            "     Running tests/late.rs (target/debug/deps/late-1a2b)\n",
            "Post"
        ),
    );
    assert_eq!(select(&job, STEP), expected, "{job}");
    // another command or guard in the failed step could account for its failure
    for other in [
        "     Running `rust/target/debug/pg-policy --check`\n",
        "repository guard: changelog_fragment\n",
    ] {
        assert!(sel(&format!("{other}{early}")).is_empty(), "{other}");
        assert!(sel(&format!("{early}{other}")).is_empty(), "{other}");
    }
    // a passing program before the failing one, and a hint between the case and the summary
    let passing = "     Running tests/other.rs (target/debug/deps/other-1a2b)\ntest result: ok. 3 passed; 0 failed; 0 ignored\n";
    assert_eq!(sel(&format!("{passing}{early}")), expected);
    let moved: Vec<_> = early.lines().collect();
    let between = [moved[0], moved[2], moved[1], moved[3]].join("\n");
    assert_eq!(sel(&between), expected, "{between}");
    // Cargo's final list of failed targets must name the same target
    let list = |target: &str| format!("{early}error: 1 target failed:\n    `{target}`\n");
    assert_eq!(
        sel(&list("-p pg-worker-core --test executable_fixtures")),
        expected
    );
    assert!(sel(&list("-p pg-worker-core --test other")).is_empty());
    // an executable is compared with its name
    let bin = |hint: &str| {
        format!("     Running unittests src/main.rs (target/debug/deps/tool-1a2b)\n{HINT_PREFIX}`{hint}`\ntest one ... FAILED\ntest result: FAILED. 0 passed; 1 failed; 0 ignored\n")
    };
    assert_eq!(
        sel(&bin("-p demo --bin tool")),
        BTreeSet::from([Check::Rust("demo::bin/tool one".into())])
    );
    assert!(sel(&bin("-p demo --bin other")).is_empty());
    let lib = |hint: &str, running: &str| {
        format!("     Running {running} (target/debug/deps/demo_core-1a2b)\n{HINT_PREFIX}`{hint}`\ntest one ... FAILED\ntest result: FAILED. 0 passed; 1 failed; 0 ignored\n")
    };
    assert_eq!(
        sel(&lib("-p demo-core --lib", "unittests src/lib.rs")),
        BTreeSet::from([Check::Rust("demo-core one".into())])
    );
    assert!(sel(&lib("-p demo --lib", "unittests src/lib.rs")).is_empty());
    assert!(sel(&lib("-p demo-core --lib", "tests/lib.rs")).is_empty());
    // a test or binary called `lib` is not the library
    let named_lib = |kind: &str, running: &str| {
        format!("     Running {running} (target/debug/deps/lib-1a2b)\n{HINT_PREFIX}`-p demo {kind} lib`\ntest one ... FAILED\ntest result: FAILED. 0 passed; 1 failed; 0 ignored\n")
    };
    assert_eq!(
        sel(&named_lib("--test", "tests/lib.rs")),
        BTreeSet::from([Check::Rust("demo::lib one".into())])
    );
    assert_eq!(
        sel(&named_lib("--bin", "unittests src/bin/lib.rs")),
        BTreeSet::from([Check::Rust("demo::bin/lib one".into())])
    );
}

/// Evidence that is not exactly one program with its hint, its cases and its result binds
/// nothing in the early-hint reader.
#[test]
fn an_unclear_early_hint_binds_nothing() {
    let early = RECORDED[0].0;
    let lines: Vec<_> = early.lines().collect();
    let bad = [
        // a second hint, a hint of no program, a missing program line
        format!("{early}{HINT}\n"),
        [lines[1], lines[2], lines[3]].join("\n"),
        // the hint names another program than the running one
        early.replace("tests/executable_fixtures.rs", "tests/other.rs"),
        early.replace("executable_fixtures-abcdef)", "other-abcdef)"),
        // the counts, the order, a hint of unknown words
        early.replace("1 failed", "2 failed"),
        [lines[0], lines[3], lines[2], lines[1]].join("\n"),
        early.replace("-p pg-worker-core", "-p a -p b"),
        early.replace("--test executable_fixtures`", "--test executable_fixtures --release`"),
        // a compile error, a killed program or a runner that is not libtest
        format!("{early}error[E0432]: unresolved import `x`\nerror: could not compile `demo` (lib) due to 1 previous error\n"),
        format!("{early}  process didn't exit successfully: `x` (signal: 9, SIGKILL: kill)\n"),
        format!("{early}     Summary [   0.1s] 1 tests run: 0 passed, 1 failed, 0 skipped\n"),
        // a later program that stops before its result line
        format!("{early}     Running tests/next.rs (target/debug/deps/next-1a2b)\nrunning 1 test\n"),
        // a second failed program, and a result outside any program
        format!("{early}{}\n", lines[0..4].join("\n")),
        format!("test result: FAILED. 0 passed; 1 failed\n{early}"),
    ];
    for log in bad {
        assert!(early_in(&log, STEP).is_empty(), "{log}");
        // whatever the general reader names stays its answer
        assert_eq!(sel(&log), named(&in_step(&log, STEP)), "{log}");
    }
    assert!(!early_in(early, STEP).is_empty());
}

/// The early-hint reader never changes what the general reader names: wherever that names
/// something, the job's selectors are exactly its own.
#[test]
fn the_general_reader_always_answers_first() {
    let service = [
        include_str!("fixtures/service-libtest.log"),
        include_str!("fixtures/service-nextest.log"),
    ];
    let forge = "job\tstep\t2026-12-15T11:08:00Z test module::red ... FAILED\njob\tstep\t2026-12-15T11:08:01Z test result: FAILED. 0 passed; 1 failed\njob\tstep\t2026-12-15T11:08:02Z error: test failed, to rerun pass `-p demo --test integration`\n";
    let worker = "test tests::red ... FAILED\ntest result: FAILED. 1 passed; 1 failed\nerror: test failed, to rerun pass `-p pg-worker --test process_crash`\n";
    let nextest = "Rust worker\tNextest\t2026-12-15T11:08:00Z FAIL [  0.012s] pg-worker::lease worker::holds_lease\n";
    let pytest = "FAILED tests/test_a.py::test_b - assert 1 == 2\n1 failed in 0.12s\n";
    let logs = RECORDED
        .iter()
        .map(|(log, _)| *log)
        .chain(service)
        .chain([forge, worker, nextest, pytest, ""]);
    for log in logs {
        if !named(log).is_empty() {
            assert_eq!(select(log, STEP), named(log), "{log}");
        }
    }
    // the two recorded service failures: what the general reader names stays as it is
}

pub(in crate::land) fn named_log(log: &str) -> BTreeSet<Check> {
    named(log)
}

pub(in crate::land) fn select_in(log: &str, step: &str) -> BTreeSet<Check> {
    select(&in_step(log, step), step)
}

pub(in crate::land) fn early_in(log: &str, step: &str) -> BTreeSet<Check> {
    early_hint::bind(&in_step(log, step), step)
}
