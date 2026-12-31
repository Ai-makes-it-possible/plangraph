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

const WRITER: &str =
    "pg-worker-core::executable_fixtures executable_fixtures_use_the_shared_writer";
/// The recorded logs are stored without trailing blanks; a line holding only its runner
/// timestamp had one blank in the original and gets it back.
fn restore(stored: &str) -> String {
    stored
        .lines()
        .map(|line| {
            let stamp = line.len() == 28
                && line.ends_with('Z')
                && line
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b"-:.TZ".contains(&b));
            format!("{line}{}\n", if stamp { " " } else { "" })
        })
        .collect()
}

fn early() -> String {
    restore(include_str!("fixtures/early_hint.log"))
}
fn late() -> String {
    restore(include_str!("fixtures/late_hint.log"))
}
fn list() -> String {
    restore(include_str!("fixtures/late_list.log"))
}
fn send_timeout() -> String {
    restore(include_str!("fixtures/no_hint.log"))
}
fn nextest() -> String {
    restore(include_str!("fixtures/nextest.log"))
}

const GUARD_FLOW: &str = "jobs:\n  changelog-docs:\n    name: 'Changelog fragment and docs'\n    steps:\n      - name: Fetch\n        run: git fetch\n      - env:\n          PRECHECK_BASE: x\n        run: |\n          if [ -n \"$DOCS_ONLY_BASE\" ]; then\n            export A=1\n          elif [ \"$GITHUB_EVENT_NAME\" = pull_request ]; then\n            exec cargo run --locked --quiet -p plangraph-cli --bin plangraph -- ci repository-guards --base \"$PRECHECK_BASE\" --head \"$PRECHECK_HEAD\"\n          fi\n";
const GUARD_STEP: &str = "Run if [ -n \"$DOCS_ONLY_BASE\" ]; then";

fn guard_job(failed: &[&str]) -> Value {
    let steps: Vec<Value> = ["Set up job", "Fetch", GUARD_STEP]
        .into_iter()
        .map(|name| {
            let conclusion = if failed.contains(&name) {
                "failure"
            } else {
                "success"
            };
            serde_json::json!({"name": name, "conclusion": conclusion})
        })
        .collect();
    serde_json::json!({"name": "Changelog fragment and docs", "steps": steps})
}

/// A failed repository-guards step is replayed from the workflow of the failed head.
#[test]
fn guard_step_is_accepted_from_the_failed_workflow() {
    let check = guard_step::step(
        GUARD_FLOW,
        &guard_job(&[GUARD_STEP]),
        "Changelog fragment and docs",
        "old",
        "program",
    );
    assert_eq!(
        check,
        Some(Check::Guard(vec![
            GUARD_STEP.into(),
            "ci repository-guards --base \"$PRECHECK_BASE\" --head \"$PRECHECK_HEAD\"".into(),
            "old".into(),
            "program".into()
        ]))
    );
}

/// Anything but the one known step with fixed arguments stays refused.
#[test]
fn guard_step_refuses_unknown_steps_changed_arguments_and_second_failures() {
    let name = "Changelog fragment and docs";
    assert_eq!(
        guard_step::step(GUARD_FLOW, &guard_job(&["Fetch"]), name, "o", "p"),
        None
    );
    let changed = GUARD_FLOW.replace("\"$PRECHECK_HEAD\"\n", "\"$PRECHECK_HEAD\" --skip\n");
    assert_eq!(
        guard_step::step(&changed, &guard_job(&[GUARD_STEP]), name, "o", "p"),
        None
    );
    assert_eq!(
        guard_step::step(
            GUARD_FLOW,
            &guard_job(&[GUARD_STEP, "Fetch"]),
            name,
            "o",
            "p"
        ),
        None
    );
    assert_eq!(
        guard_step::step(GUARD_FLOW, &guard_job(&[GUARD_STEP]), "Other job", "o", "p"),
        None
    );
}

/// The guard must exit 0 against the new head.
#[cfg(unix)]
#[test]
fn guard_replay_requires_exit_zero() {
    let run = |program: &str| {
        guard_step::run_command(&mut Command::new(program), Duration::from_secs(20))
    };
    assert_eq!(run("/usr/bin/true"), Ok(()));
    assert!(run("/usr/bin/false").is_err());
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// The guard program must come from a commit of origin/main, never from a branch.
#[test]
fn guard_program_must_be_a_clean_commit_of_origin_main() {
    let root = tempfile::tempdir().unwrap();
    let (origin, repo, train) = (
        root.path().join("o"),
        root.path().join("r"),
        root.path().join("t"),
    );
    std::fs::create_dir(&origin).unwrap();
    git_in(&origin, &["init", "-q", "--bare", "-b", "main"]);
    git_in(
        root.path(),
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            repo.to_str().unwrap(),
        ],
    );
    git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "main"]);
    git_in(&repo, &["push", "-q", "origin", "HEAD:main"]);
    git_in(&repo, &["fetch", "-q", "origin"]);
    let on_main = git_in(&repo, &["rev-parse", "HEAD"]);
    git_in(&repo, &["checkout", "-q", "-b", "branch"]);
    git_in(
        &repo,
        &["commit", "-q", "--allow-empty", "-m", "branch only"],
    );
    let on_branch = git_in(&repo, &["rev-parse", "HEAD"]);
    git_in(
        root.path(),
        &[
            "clone",
            "-q",
            repo.to_str().unwrap(),
            train.to_str().unwrap(),
        ],
    );

    assert_eq!(guard_step::protected_main(&train), Ok(on_main.clone()));
    assert_eq!(guard_step::on_main(&train, &on_main), Ok(on_main.clone()));
    let refused = guard_step::on_main(&train, &on_branch).unwrap_err();
    assert!(refused.contains("is not on origin/main"), "{refused}");
    let unknown = guard_step::on_main(&train, &"0".repeat(40)).unwrap_err();
    assert!(unknown.contains("is unknown"), "{unknown}");

    assert_eq!(guard_step::clean_at(&train, &on_branch), Ok(()));
    assert!(guard_step::clean_at(&train, &on_main).is_err());
    std::fs::write(train.join("stray"), "x").unwrap();
    assert!(guard_step::clean_at(&train, &on_branch).is_err());
}

/// The program is built from the verified checkout's manifest and runs on the head's repository.
#[test]
fn guard_command_builds_the_program_checkout_and_runs_in_the_head_checkout() {
    let command = guard_step::command(Path::new("/p/rust/Cargo.toml"), Path::new("/h"), "b", "h");
    let args: Vec<_> = command
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(args.join(" ").contains("--manifest-path /p/rust/Cargo.toml -p plangraph-cli --bin plangraph -- ci repository-guards --base b --head h"));
    assert_eq!(command.get_current_dir(), Some(Path::new("/h")));
    let base = command.get_envs().find(|(key, _)| *key == "CHANGELOG_BASE");
    assert_eq!(base.and_then(|(_, value)| value), Some("b".as_ref()));
}

/// A replay that finds no passing test keeps its argv, directory, environment names and test list.
#[test]
fn rust_replay_facts_list_the_launch_without_environment_values() {
    let mut run = nextest_command("p/Cargo.toml", "p", "p::t", "binary_id(=p::t)");
    run.current_dir("/work/train/rust")
        .env("PLANGRAPH_PROBE_NAME", "secret-value")
        .env_remove("HOME");
    let text = probe::launch(&run);
    assert!(text.contains("argv:\n  nextest\n  run\n"), "{text}");
    assert!(text.contains("  binary_id(=p::t)\n"), "{text}");
    assert!(text.contains("cwd: /work/train/rust\n"), "{text}");
    assert!(text.contains("  PLANGRAPH_PROBE_NAME\n"), "{text}");
    assert!(
        !text.contains("secret-value") && !text.contains("  HOME\n"),
        "{text}"
    );
    let list = probe::list_command(&run);
    let args: Vec<_> = list
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args.iter().filter(|a| *a == "list").count(), 1);
    assert!(
        args.join(" ").ends_with("--message-format oneline"),
        "{args:?}"
    );
    assert!(
        !args
            .iter()
            .any(|a| a.starts_with("--no-tests") || a == "run"),
        "{args:?}"
    );
    assert!(args.contains(&"binary_id(=p::t)".to_owned()));
    assert_eq!(list.get_current_dir(), run.get_current_dir());
}

/// The replay names the package and builds only the replayed binary, not the workspace.
#[test]
fn rust_replay_builds_only_the_package_and_binary_of_the_failed_test() {
    let args = |binary: &str| -> String {
        nextest_command("pg-spawnd/Cargo.toml", "pg-spawnd", binary, "f")
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let test = args("pg-spawnd::native_resume_route");
    assert!(test.contains("-p pg-spawnd --test native_resume_route --no-tests=fail"));
    assert!(args("pg-spawnd::bin/pg_jail").contains("-p pg-spawnd --bin pg_jail"));
    assert!(args("pg-spawnd").contains("-p pg-spawnd --lib"));
    assert!(!test.contains("--workspace"));
}

/// Recorded runner logs (CI runs of pull requests 1866, 1868, 1877 and 1882), cut to one target.
#[test]
fn paired_job_replay_keeps_both_jobs() {
    let exact = BTreeSet::from([Check::Rust(WRITER.into())]);
    // The docs job printed Cargo's hint before the failed case: it binds to its own target.
    assert_eq!(named(&early()), exact);
    // The Linux job printed its hint after the summary.
    assert_eq!(named(&late()), exact);
    // Without that hint the final failed-target list names the target of the `Running` line.
    let hintless: String = late()
        .lines()
        .filter(|l| !l.contains("test failed"))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(named(&format!("{hintless}{}", list())), exact);
    // Another target after the failure changes nothing.
    let other = "     Running tests/other.rs (target/debug/deps/other-1)\ntest result: ok. 1 passed; 0 failed\n";
    assert_eq!(named(&format!("{hintless}{other}{}", list())), exact);
    assert_eq!(named(&format!("{}{other}", late())), exact);
    // Two failing targets keep their own cases whatever the hint order.
    let second = "     Running tests/second.rs (target/debug/deps/second-1)\n\
        error: test failed, to rerun pass `-p demo --test second`\n\
        test second_case ... FAILED\n\
        test result: FAILED. 0 passed; 1 failed\n";
    assert_eq!(
        named(&format!("{}{second}", early())),
        BTreeSet::from([
            Check::Rust(WRITER.into()),
            Check::Rust("demo::second second_case".into())
        ])
    );
}

/// An unbound failure is replayed as a whole target; with no target at all nothing is derived.
#[test]
fn incomplete_replay_runs_nothing() {
    let running = "     Running tests/executable_fixtures.rs (target/debug/deps/x-1)\n";
    let hint = "error: test failed, to rerun pass `-p pg-worker-core --test executable_fixtures`\n";
    let failed = "test executable_fixtures_use_the_shared_writer ... FAILED\ntest result: FAILED. 0 passed; 1 failed\n";
    let target = BTreeSet::from([Check::Target("pg-worker-core::executable_fixtures".into())]);
    // A hint without any failed case (a crash or a timeout) replays the whole target.
    assert_eq!(named(&format!("{running}{hint}")), target);
    // Failed cases with neither hint nor list name no target.
    assert!(named(&format!("{running}{failed}")).is_empty());
    // Two hints in one section are ambiguous: both targets run whole.
    let two = hint.replace("executable_fixtures", "other");
    assert_eq!(named(&format!("{running}{hint}{two}{failed}")).len(), 2);
    assert!(named("").is_empty());
}

/// A named case and a whole target both need their own reported pass.
#[test]
fn execution_requires_an_exact_pass_before_publishing() {
    let target = Check::Target("demo::setup".into());
    assert!(reported(
        &target,
        "",
        "        PASS [   0.012s] demo::setup one\n"
    ));
    for silent in [
        "",
        "        SKIP [ 0.0s] demo::setup one\n",
        "        PASS [ 0.1s] demo::other one\n",
    ] {
        assert!(!reported(&target, "", silent), "{silent}");
    }
}

/// Recorded nextest output repeats child libtest records; only its FAIL lines name cases.
#[test]
fn service_replay_requires_both_target_identities() {
    assert_eq!(
        named(&nextest()),
        BTreeSet::from([Check::Rust(
            "plangraph-cli::keeper_storage_schema connected_keeper_sockets_have_the_kernel_send_timeout".into()
        )])
    );
    // The no-fail-fast libtest record without hint nor list names no target of its own.
    assert!(named(&send_timeout()).is_empty());
    let list = "error: 1 target failed:\n    `-p plangraph-cli --test keeper_pg_send_timeout`\n";
    assert_eq!(
        named(&format!("{}{list}", send_timeout())),
        BTreeSet::from([
            Check::Rust("plangraph-cli::keeper_pg_send_timeout every_keeper_postgres_connector_preserves_dsn_override".into()),
            Check::Rust("plangraph-cli::keeper_pg_send_timeout connected_keeper_sockets_have_the_kernel_send_timeout".into()),
        ])
    );
}

/// A job log past the first mebibyte keeps its failed test at the end: the replay reads the long
/// form of the log and never falls back to the failed-step listing, which old runs no longer have.
#[test]
fn long_job_logs_are_read_to_their_failed_test() {
    struct Forge;
    impl Github for Forge {
        fn pages(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            unreachable!()
        }
        fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            unreachable!()
        }
        fn log(&mut self, _: u64) -> Result<String, String> {
            Ok("compiling\n[log truncated at 1 MiB]".into())
        }
        fn full_log(&mut self, _: u64) -> Result<String, String> {
            Ok(format!("compiling\n{}", late()))
        }
        fn rerun(&mut self, _: u64) -> Result<(), String> {
            unreachable!()
        }
    }
    let red = Red {
        failed_head: "a".repeat(40),
        run: 1,
        attempt: 1,
        jobs: vec![7],
    };
    assert!(!named(&failed_log(&mut Forge, &red, 7)).is_empty());
}

/// A test that moved to another binary since an older failed run is replayed where it lives now.
#[test]
fn a_moved_test_is_replayed_by_its_current_binary_only() {
    let old = "plangraph-cli::keeper_pg_send_timeout connected_keeper_sockets_have_the_kernel_send_timeout";
    let new = "plangraph-cli::keeper_storage_schema connected_keeper_sockets_have_the_kernel_send_timeout";
    let other = "plangraph-cli::keeper_pg_send_timeout another_test";
    let both: BTreeSet<Check> = [old, new, other].map(|s| Check::Rust(s.into())).into();
    assert_eq!(moved::sibling(old, &both), Some(new));
    assert_eq!(moved::sibling(new, &both), Some(old));
    assert_eq!(moved::sibling(other, &both), None);
    let alone: BTreeSet<Check> = [Check::Rust(old.into())].into();
    assert_eq!(moved::sibling(old, &alone), None);
    let listing = format!("{new}\n{other} (ignored)\n");
    assert!(moved::lists(&listing, new));
    assert!(moved::lists(&listing, other));
    assert!(!moved::lists(&listing, old));
}
