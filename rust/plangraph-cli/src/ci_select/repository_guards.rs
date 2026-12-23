//! Repository guard commands shared by CI and local fast checks.
use super::{args::Args, selection};
use pg_worker_core::{gate_path_tables::read_gate_paths, host_command};
use std::{
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const GUARD_LIMIT: Duration = Duration::from_secs(30 * 60);

const REPOSITORY_GUARDS: &[&[&str]] = &[
    &[
        "test",
        "-p",
        "plangraph-cli",
        "--lib",
        "ci_select::input_tests",
    ],
    &[
        "test",
        "-p",
        "pg-worker-core",
        "--test",
        "executable_fixtures",
    ],
    &["run", "-p", "pg-policy", "--", "--check-changelog-docs"],
    &[
        "test",
        "-p",
        "plangraph-cli",
        "--lib",
        "land::docs_fold::spawner_size_and_prompt_rules_pointer",
    ],
];

const EARLY_CI_GUARDS: &[&[&str]] = &[
    &[
        "test",
        "-p",
        "plangraph-cli",
        "--lib",
        "land::main_gh_tests::the_matrix_file_names_every_job_of_the_workflow",
    ],
    &[
        "test",
        "-p",
        "plangraph-cli",
        "--test",
        "ci_workflow_rules",
        "every_job_has_a_distinct_name_and_every_pinned_name_exists",
    ],
    &[
        "test",
        "-p",
        "pg-spawnd",
        "--test",
        "ci_merge_policy",
        "draft_lane",
    ],
];

/// Detect additional inputs that can affect workflow admission or job inventory.
fn early_path(path: &str) -> bool {
    path.starts_with(".github/")
        || path.starts_with("rust/plangraph-cli/src/ci_select/")
        || path.starts_with("rust/pg-policy/")
        || path.starts_with("rust/pg-hook/")
        || path.starts_with("tools/ci_")
        || path.starts_with("tools/check_")
        || path.starts_with("tools/new_code_")
        || path.starts_with("deploy/ci-watch/")
        || pg_worker_core::writer_docs_map::is_policy_path(path)
        || matches!(
            path,
            "rust/plangraph-cli/src/land/cut_gate.rs"
                | "rust/plangraph-cli/src/land/main_gh_tests.rs"
                | ".filesize-allow"
                | ".filesize-baseline"
        )
}

/// Enable early guards for a protected or CI input path, or when gate authority is unreadable.
fn needs_early_guards(root: &Path, paths: &[String]) -> bool {
    read_gate_paths(root).map_or(true, |gate| {
        paths
            .iter()
            .any(|path| gate.is_match(path) || early_path(path))
    })
}

/// Include the same repository and workflow checks in local fast checks on gate edits.
pub(crate) fn early_commands(
    root: &Path,
    paths: &[String],
) -> impl Iterator<Item = &'static [&'static str]> {
    let needed = needs_early_guards(root, paths);
    REPOSITORY_GUARDS
        .iter()
        .chain(EARLY_CI_GUARDS)
        .copied()
        .filter(move |_| needed)
}

/// Form the single-package Cargo invocation for a named guard.
pub(crate) fn cargo_args(guard: &[&'static str]) -> Vec<&'static str> {
    let (verb, args) = guard.split_first().expect("repository guard Cargo verb");
    [*verb, "--locked", "--manifest-path", "rust/Cargo.toml"]
        .into_iter()
        .chain(args.iter().copied())
        .collect()
}

/// Run every PR guard in its owning package and report all failures.
pub(crate) fn run(root: &Path, argv: &[String]) -> Result<(), String> {
    let args = Args::parse(argv, &[], &["base", "head"])?;
    let early = if argv.is_empty() {
        false
    } else {
        let paths = selection::committed_paths(
            root,
            "pull_request",
            args.required("base")?,
            args.required("head")?,
        )?;
        needs_early_guards(root, &paths)
    };
    repository_guards_with(Path::new("cargo"), early, None)
}

/// Run the guards for a change the caller has listed already, every one ending by `end`.
pub(crate) fn run_for(root: &Path, paths: &[String], end: Instant) -> Result<(), String> {
    let early = needs_early_guards(root, paths);
    repository_guards_with(Path::new("cargo"), early, Some(end))
}

/// Run the guard inventory using the supplied Cargo executable.
fn repository_guards_with(cargo: &Path, early: bool, end: Option<Instant>) -> Result<(), String> {
    let mut failures = Vec::new();
    let extra = if early { EARLY_CI_GUARDS } else { &[] };
    let count = REPOSITORY_GUARDS.len() + extra.len();
    for argv in REPOSITORY_GUARDS.iter().chain(extra) {
        let (verb, args) = argv.split_first().expect("repository guard Cargo verb");
        let guard = args.last().expect("repository guard name");
        println!("repository guard: {guard}");
        let mut command = Command::new(cargo);
        command.args(cargo_args(argv)).stdin(Stdio::null());
        let limit = Instant::now() + GUARD_LIMIT;
        let deadline = end.map_or(limit, |end| end.min(limit));
        if let Err(error) = run_guard(&mut command, verb == &"test", deadline) {
            failures.push(format!("{guard}: {error}"));
        }
    }
    println!(
        "repository guards: {}/{} passed",
        count - failures.len(),
        count
    );
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

/// Require a passing libtest count in addition to a successful Cargo test exit.
fn run_guard(command: &mut Command, test: bool, deadline: Instant) -> Result<(), String> {
    let status = if test {
        command.args(["--", "--color", "never"]);
        let output = host_command::capture_with_environment_until(command, deadline)
            .map_err(|error| error.to_string())?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        print!("{stdout}");
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        if output.status.success()
            && !stdout.lines().any(|line| {
                line.strip_prefix("test result: ok. ")
                    .and_then(|summary| summary.split_once(" passed;"))
                    .and_then(|(passed, _)| passed.parse::<usize>().ok())
                    .is_some_and(|passed| passed > 0)
            })
        {
            return Err("no passing tests reported".into());
        }
        output.status
    } else {
        host_command::stream_until(command, deadline).map_err(|error| error.to_string())?
    };
    status
        .success()
        .then_some(())
        .ok_or_else(|| status.to_string())
}

/// Require every guard independently of suite selection.
#[test]
fn repository_guard_list_includes_every_required_guard() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert_eq!(
        REPOSITORY_GUARDS
            .iter()
            .map(|args| args.join(" "))
            .collect::<Vec<_>>(),
        [
            "test -p plangraph-cli --lib ci_select::input_tests",
            "test -p pg-worker-core --test executable_fixtures",
            "run -p pg-policy -- --check-changelog-docs",
            "test -p plangraph-cli --lib land::docs_fold::spawner_size_and_prompt_rules_pointer",
        ]
    );
    for path in [
        ".github/actions/setup-rust/action.yml",
        "rust/plangraph-cli/src/land/go_verify.rs",
        "tools/new_code_decisions_index.txt",
        "docs-map.d/fixture.map",
        "nested/.gitattributes",
    ] {
        assert_eq!(early_commands(&root, &[path.into()]).count(), 7, "{path}");
    }
    assert_eq!(
        early_commands(&root, &["docs/specs/fixture.md".into()]).count(),
        0
    );
}

/// Treat a successful zero-match Cargo run as a guard failure and report all failures.
#[cfg(unix)]
#[test]
fn repository_guards_reject_zero_matches_and_report_later_failures() {
    let dir = tempfile::tempdir().unwrap();
    let cargo = pg_worker_core::executable_test_support::write_ready_script(
        dir.path(),
        "cargo",
        r#"#!/bin/sh
case "$*" in
  *--check-changelog-docs) exit 7 ;;
  *executable_fixtures*) printf 'test result: ok. 1 passed; 0 failed\n' ;;
  *) printf 'test result: ok. 0 passed; 0 failed\n' ;;
esac
"#,
    );
    assert_eq!(
        repository_guards_with(&cargo, false, None).unwrap_err(),
        concat!(
            "ci_select::input_tests: no passing tests reported\n",
            "--check-changelog-docs: exit status: 7\n",
            "land::docs_fold::spawner_size_and_prompt_rules_pointer: no passing tests reported"
        ),
    );
}

/// Gate-file changes plan the same early checks used by the coordinate-aware PR guard.
#[cfg(unix)]
#[test]
fn repository_guards_run_the_early_gate_edit_checks() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture = tempfile::tempdir().unwrap();
    let cargo = pg_worker_core::executable_test_support::write_ready_script(
        fixture.path(),
        "cargo",
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$(dirname "$0")/calls"
printf 'test result: ok. 1 passed; 0 failed\n'
"#,
    );
    let calls_path = fixture.path().join("calls");
    std::fs::write(&calls_path, "").unwrap();
    repository_guards_with(&cargo, false, None).unwrap();
    let regular_calls = std::fs::read_to_string(&calls_path).unwrap();
    std::fs::remove_file(&calls_path).unwrap();
    repository_guards_with(&cargo, true, None).unwrap();
    let calls = std::fs::read_to_string(calls_path).unwrap();
    let early = [
        "test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib land::main_gh_tests::the_matrix_file_names_every_job_of_the_workflow",
        "test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test ci_workflow_rules every_job_has_a_distinct_name_and_every_pinned_name_exists",
        "test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test ci_merge_policy draft_lane",
    ];
    assert!(calls.starts_with(&regular_calls), "{calls}");
    let invoked: Vec<_> = calls
        .lines()
        .map(|call| {
            if call.starts_with("test ") {
                call.strip_suffix(" -- --color never")
                    .expect("repository guards request uncolored libtest output")
            } else {
                call
            }
        })
        .collect();
    assert_eq!(&invoked[regular_calls.lines().count()..], early);
    let planned: Vec<_> = early_commands(&root, &[".github/workflows/tests.yml".into()])
        .map(|args| cargo_args(args).join(" "))
        .collect();
    assert_eq!(invoked, planned);
    assert_eq!(
        early_commands(&root, &["changelog.d/CHANGE.md".into()]).count(),
        0
    );
}
