//! Preflight inventory, prerequisite and receipt checks through the owned-worktree runner.
use super::{assert_exit, Repo};
use pg_worker_core::executable_test_support::write_executable;
use std::{
    fs,
    process::{Command, Output},
};

const TARGET: &str = "x86_64-pc-windows-gnu";

/// A checkout with a selector for Rust changes, one workspace crate and passing check stubs.
fn seeded() -> (Repo, String) {
    let repo = Repo::new();
    for dir in [
        "rust/worker-core/src",
        "tools/split",
        "tests",
        "bin",
        "cargo/bin",
    ] {
        fs::create_dir_all(repo.root.join(dir)).unwrap();
    }
    repo.write_selector("print('full=false\\nrust=true\\npytest=false')\n");
    for stub in [
        "tools/ci_commit_gate.py",
        "tools/check_file_size.py",
        "tools/check_changelog_docs.py",
        "tools/split/scrub_check.py",
        "tools/split/build_examples.py",
    ] {
        repo.write(stub, "");
    }
    repo.write(
        "tests/test_spawner_import_guard.py",
        "def test_no_bare_python_subprocesses():\n    pass\n",
    );
    repo.write(
        "rust/Cargo.toml",
        "[workspace]\nmembers = [\"worker-core\"]\n",
    );
    repo.write(
        "rust/worker-core/Cargo.toml",
        "[package]\nname = \"pg-worker-core\"\nversion = \"0.0.0\"\n",
    );
    repo.write("rust/worker-core/src/lib.rs", "");
    let base = repo.commit("base");
    write_executable(
        repo.root.join("bin/cargo"),
        r#"#!/bin/sh
case "$*" in $FAIL_CARGO) exit 1 ;; esac
case "$1" in
nextest) echo '{"rust-suites":{}}' ;;
metadata) echo '{"packages":[]}' ;;
test) echo 'test result: ok. 1 passed; 0 failed; 0 ignored' ;;
esac
"#,
    );
    // Stands for an interpreter with pytest, psycopg and yaml, which a test host need not have.
    // The examples script gets the opted-in database and a schema of its own.
    write_executable(
        repo.root.join("bin/guard-python"),
        r#"#!/bin/sh
case "$*" in
*--version*) exit 0 ;;
*"import psycopg"*) test -z "$NO_PSYCOPG"; exit ;;
*"-m pytest -q tests/test_spawner_import_guard.py"*)
    ! grep -q 'assert False' tests/test_spawner_import_guard.py
    exit ;;
*build_examples.py*)
    test "$PG_DSN" = "$EXPECTED_DSN" || exit 3
    test -z "$PLANGRAPH_TEST_PG_DSN" || exit 5
    case "$PG_SCHEMA" in examples_*) ;; *) exit 4 ;; esac
    ! grep -q SystemExit tools/split/build_examples.py
    exit ;;
esac
exit 0
"#,
    );
    // The psql fixture sees the original DSN, and the timeout is set before the DROP.
    write_executable(
        repo.root.join("bin/psql"),
        r#"#!/bin/sh
case "$*" in
*--version*) exit 0 ;;
*"SELECT 1"*) test -z "$NO_POSTGRES"; exit ;;
*DROP\ SCHEMA*)
    test "$2" = "$EXPECTED_DSN" || exit 3
    case "$*" in *"SET statement_timeout = '5s'"*DROP\ SCHEMA*) ;; *) exit 4 ;; esac
    if test -n "$STALL_CLEANUP"; then sleep 30; fi
    touch "$CLEANUP_RECORD"
    ;;
esac
"#,
    );
    // Off PATH, as on a service host: only the rustup directory of CARGO_HOME holds it.
    write_executable(
        repo.root.join("cargo/bin/rustup"),
        "#!/bin/sh\nprintf '%s\\n' $INSTALLED\n",
    );
    (repo, base)
}

/// A test server that nothing serves: the stubs do not connect.
const TEST_DSN: &str = "postgresql://postgres@/keeper?host=%2Fnonexistent";

fn run(repo: &Repo, args: &[&str], installed: &str, fail_cargo: &str) -> Output {
    command(repo, args, installed, fail_cargo).output().unwrap()
}

fn command(repo: &Repo, args: &[&str], installed: &str, fail_cargo: &str) -> Command {
    let path = std::env::join_paths(
        std::iter::once(repo.root.join("bin"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let mut command = repo.command(super::runtime_paths::plangraph_binary());
    command
        .arg("fast-checks")
        .args(args)
        .env("PATH", path)
        .env("CARGO_HOME", repo.root.join("cargo"))
        .env("PLANGRAPH_PYTHON", repo.root.join("bin/guard-python"))
        .env("PLANGRAPH_TEST_PG_DSN", TEST_DSN)
        .env("EXPECTED_DSN", TEST_DSN)
        .env("CLEANUP_RECORD", repo.root.join("cleanup-record"))
        .env("PG_DSN", "postgresql://live.invalid/keeper")
        .env(
            "PLANGRAPH_CARGO_TARGET_DIR",
            repo.home.path().join("target"),
        )
        .env("PG_FAST_CHECK_SLOT_WAIT_S", "60")
        .env("INSTALLED", installed)
        .env("FAIL_CARGO", fail_cargo);
    command
}

fn plan_lines(repo: &Repo, base: &str, path: &str, installed: &str) -> String {
    let output = run(
        repo,
        &["--plan", "--base", base, "--files", path],
        installed,
        "",
    );
    assert_exit(&output, 0);
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn the_plan_lists_the_train_checks_and_names_what_this_host_cannot_run() {
    let (repo, base) = seeded();
    let rust = "rust/worker-core/src/lib.rs";
    let installed = plan_lines(&repo, &base, rust, TARGET);
    for line in [
        "windows-cross: cargo check --manifest-path rust/Cargo.toml --target x86_64-pc-windows-gnu --all-targets -p pg-worker-core",
        "rust/check-without-test-features: cargo check --manifest-path rust/Cargo.toml -p pg-worker-core",
    ] {
        assert!(installed.lines().any(|seen| seen == line), "{line}: {installed}");
    }
    let lacking = plan_lines(&repo, &base, rust, "x86_64-unknown-linux-gnu");
    assert!(!lacking.contains("windows-cross:"), "{lacking}");
    assert!(
        lacking.contains(&format!(
            "not run on this host: windows-cross (target {TARGET} is not installed)"
        )),
        "{lacking}"
    );
    let stale = plan_lines(&repo, &base, "examples/rendered/demo.html", TARGET);
    assert!(
        stale.contains("rendered-examples: python3 tools/split/build_examples.py --check"),
        "{stale}"
    );
    let args = [
        "--plan",
        "--base",
        &base,
        "--files",
        "examples/rendered/demo.html",
    ];
    let output = command(&repo, &args, TARGET, "")
        .env("NO_PSYCOPG", "1")
        .output()
        .unwrap();
    assert_exit(&output, 0);
    let without = String::from_utf8(output.stdout).unwrap();
    assert!(!without.contains("rendered-examples:"), "{without}");
    assert!(
        without.contains("not run on this host: rendered-examples (no Python"),
        "{without}"
    );
}

#[test]
fn candidate_preflight_covers_seeded_per_part_failures() {
    let faults = [
        (
            "rendered-examples",
            "tools/split/build_examples.py",
            "raise SystemExit(1)\n",
            "",
        ),
        (
            "rust-test-env",
            "tests/test_spawner_import_guard.py",
            "def test_no_bare_python_subprocesses():\n    assert False\n",
            "",
        ),
        ("windows-cross", "", "", "check*--target*"),
        (
            "rust/check-without-test-features",
            "",
            "",
            "check --manifest-path rust/Cargo.toml -p *",
        ),
    ];
    for (label, file, content, fail_cargo) in faults {
        let (repo, base) = seeded();
        if !file.is_empty() {
            repo.write(file, content);
        }
        repo.write("rust/worker-core/src/lib.rs", "pub fn seeded() {}\n");
        fs::create_dir_all(repo.root.join("examples/rendered")).unwrap();
        repo.write("examples/rendered/demo.html", "<p>stale</p>\n");
        repo.commit("seeded head");
        let output = run(
            &repo,
            &["--owned-worktree", "--base", &base],
            TARGET,
            fail_cargo,
        );
        let seen = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_ne!(output.status.code(), Some(0), "{label}: {seen}");
        assert!(
            seen.contains(&format!("fast-checks: failed: {label}\n")),
            "{label}: {seen}"
        );
    }
    let (repo, base) = seeded();
    repo.write("rust/worker-core/src/lib.rs", "pub fn clean() {}\n");
    fs::create_dir_all(repo.root.join("examples/rendered")).unwrap();
    repo.write("examples/rendered/demo.html", "<p>current</p>\n");
    repo.commit("clean head");
    let clean = run(&repo, &["--owned-worktree", "--base", &base], TARGET, "");
    assert_exit(&clean, 0);
    let seen = String::from_utf8_lossy(&clean.stdout);
    assert!(seen.contains("rendered-examples wall seconds:"), "{seen}");
}

/// The owned runner records an applicable unavailable check as pending and exits nonzero.
#[test]
fn the_examples_check_names_the_database_or_python_it_lacks() {
    for (missing, explanation) in [
        ("NO_PSYCOPG", "no Python with psycopg and yaml"),
        (
            "NO_POSTGRES",
            "cannot connect to the authorized PostgreSQL test database",
        ),
    ] {
        let (repo, base) = seeded();
        fs::create_dir_all(repo.root.join("examples/rendered")).unwrap();
        repo.write("examples/rendered/demo.html", "<p>stale</p>\n");
        let head = repo.commit("examples");
        let output = command(&repo, &["--owned-worktree", "--base", &base], TARGET, "")
            .env(missing, "1")
            .output()
            .unwrap();
        assert_exit(&output, 77);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains(explanation), "{stdout}");
        let stamp = pg_worker_core::worktree::fast_check_stamp(&repo.root, &head).unwrap();
        let receipt = fs::read_to_string(stamp).unwrap();
        assert!(receipt.contains("result pending\n"), "{receipt}");
        assert!(receipt.contains("check rendered-examples"), "{receipt}");
        assert!(!pg_worker_core::fast_check_stamp::green(&repo.root, &head));
    }
}

/// A pytest-only virtualenv cannot shadow the configured interpreter for examples.
#[test]
fn examples_use_an_interpreter_with_the_required_imports() {
    let (repo, base) = seeded();
    fs::create_dir_all(repo.root.join(".venv/bin")).unwrap();
    write_executable(
        repo.root.join(".venv/bin/python"),
        r#"#!/bin/sh
case "$*" in *--version*) exit 0 ;; esac
exit 1
"#,
    );
    let seen = plan_lines(&repo, &base, "examples/rendered/demo.html", TARGET);
    assert!(seen.contains("rendered-examples:"), "{seen}");
}

/// Only packages reached by the diff contribute to the ordinary Windows preflight.
#[test]
fn an_unrelated_package_does_not_trigger_the_windows_check() {
    let (repo, _) = seeded();
    fs::create_dir_all(repo.root.join("rust/other/src")).unwrap();
    repo.write(
        "rust/Cargo.toml",
        "[workspace]\nmembers = [\"worker-core\", \"other\"]\n",
    );
    repo.write(
        "rust/other/Cargo.toml",
        "[package]\nname = \"unrelated\"\nversion = \"0.0.0\"\n",
    );
    repo.write("rust/other/src/lib.rs", "");
    let base = repo.commit("add unrelated package");
    let seen = plan_lines(&repo, &base, "rust/other/src/lib.rs", TARGET);
    assert!(seen.contains("rust/check-without-test-features:"), "{seen}");
    assert!(!seen.contains("windows-cross"), "{seen}");
}

/// Cleanup must run through a libpq client with the DSN's unmodified TLS options.
#[test]
fn example_schema_cleanup_uses_the_dsn_and_a_statement_timeout() {
    let (repo, base) = seeded();
    fs::create_dir_all(repo.root.join("examples/rendered")).unwrap();
    repo.write("examples/rendered/demo.html", "<p>current</p>\n");
    repo.commit("examples");
    let dsn =
        "postgresql://fixture@db.invalid/keeper?sslmode=verify-full&sslrootcert=/fixture/ca.pem";
    let output = command(&repo, &["--owned-worktree", "--base", &base], TARGET, "")
        .env("PLANGRAPH_TEST_PG_DSN", dsn)
        .env("EXPECTED_DSN", dsn)
        .output()
        .unwrap();
    assert_exit(&output, 0);
    assert!(repo.root.join("cleanup-record").is_file());
}

/// When PostgreSQL stops responding to a DROP, the runner still exits and records failure.
#[test]
fn cleanup_cannot_hold_the_build_slot_indefinitely() {
    let (repo, base) = seeded();
    fs::create_dir_all(repo.root.join("examples/rendered")).unwrap();
    repo.write("examples/rendered/demo.html", "<p>current</p>\n");
    let head = repo.commit("examples");
    let output = command(&repo, &["--owned-worktree", "--base", &base], TARGET, "")
        .env("STALL_CLEANUP", "1")
        .output()
        .unwrap();
    assert_exit(&output, 1);
    assert!(!repo.root.join("cleanup-record").exists());
    let stamp = pg_worker_core::worktree::fast_check_stamp(&repo.root, &head).unwrap();
    let receipt = fs::read_to_string(stamp).unwrap();
    assert!(receipt.contains("result red\n"), "{receipt}");
    assert!(
        receipt.contains("check rendered-examples rc=-1 "),
        "{receipt}"
    );
}

/// The joined check uses the full inventory once even if only one Windows crate changed.
#[test]
fn joined_fast_checks_select_the_full_windows_inventory_once() {
    let (repo, base) = seeded();
    let output = run(
        &repo,
        &[
            "--plan",
            "--joined-windows",
            "--base",
            &base,
            "--files",
            "rust/worker-core/src/lib.rs",
        ],
        TARGET,
        "",
    );
    assert_exit(&output, 0);
    let seen = String::from_utf8_lossy(&output.stdout);
    let windows = seen
        .lines()
        .filter(|line| line.starts_with("windows-cross:"))
        .collect::<Vec<_>>();
    assert_eq!(windows.len(), 1, "{seen}");
    assert!(
        windows[0].ends_with("-p pg-worker-core -p pg-spawnd -p pg-jail"),
        "{seen}"
    );
}
