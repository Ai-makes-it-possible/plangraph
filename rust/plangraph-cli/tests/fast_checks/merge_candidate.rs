use super::{assert_exit, fast_check_stamp, write_executable, Repo, SELECTOR};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

/// Legacy train admission selects the gate from the frozen base tree.
#[test]
fn train_admission_checks_the_selector_at_the_frozen_base() {
    let repo = Repo::new();
    let foreign = repo.commit("base without a selector");
    repo.write(SELECTOR, "");
    let python = repo.commit("base with the Python selector");
    let rust_selector = "rust/plangraph-cli/src/ci_select/mod.rs";
    fs::create_dir_all(repo.root.join(rust_selector).parent().unwrap()).unwrap();
    fs::remove_file(repo.root.join(SELECTOR)).unwrap();
    repo.write(rust_selector, "");
    let rust = repo.commit("base with the Rust selector");
    let admit = |base| repo.cli(&["--require-merge-candidate", &rust, "--base", base]);

    // A selector introduced by the proposed head does not opt the frozen base in.
    assert_exit(&admit(&foreign), 0);
    for base in [&python, &rust] {
        let refusal = admit(base);
        assert_exit(&refusal, 1);
        assert!(
            String::from_utf8_lossy(&refusal.stderr).contains("cannot read current origin/main"),
            "{refusal:?}"
        );
    }
    let invalid = admit(&"0".repeat(40));
    assert_exit(&invalid, 1);
    assert!(
        String::from_utf8_lossy(&invalid.stderr).contains("ls-tree"),
        "{invalid:?}"
    );
}

/// A source-side edit during a check cannot change the committed candidate or its stamp.
#[test]
fn queue_gate_tests_the_candidate_and_refuses_a_stale_main() {
    let repo = Repo::new();
    repo.write(SELECTOR, "");
    repo.write("api.rs", "pub fn original() {}\n");
    let base = repo.commit("base");
    repo.write("caller.rs", "mod api; fn main() { api::original(); }\n");
    let head = repo.commit("add caller");
    repo.git(&["remote", "add", "origin", "."]);
    repo.git(&["update-ref", "refs/heads/main-fixture", &head]);
    repo.git(&["update-ref", "refs/heads/main", &base]);
    repo.git(&["symbolic-ref", "HEAD", "refs/heads/main-fixture"]);
    repo.git(&["checkout", "-q", "main"]);
    repo.write("main-only.txt", "main advanced independently\n");
    let first_main = repo.commit("advance main");
    repo.git(&["checkout", "-q", "main-fixture"]);
    repo.git(&["update-ref", "refs/remotes/origin/main", &first_main]);

    let sysroot = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    assert_exit(&sysroot, 0);
    let sysroot = String::from_utf8(sysroot.stdout).unwrap();
    let rustc = Path::new(sysroot.trim()).join("bin/rustc");
    let bin = repo.home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    write_executable(
        bin.join("cargo"),
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$COMMANDS"
case "$1" in
fmt) printf 'source edited during checks\n' > "$SOURCE/caller.rs" ;;
clippy) "$FIXTURE_RUSTC" --emit=metadata -o "$CARGO_TARGET_DIR/fixture.rmeta" caller.rs ;;
test) echo 'test result: ok. 1 passed; 0 failed; 0 ignored' ;;
*) exit 99 ;;
esac
"#,
    );
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let commands = repo.home.path().join("commands");
    let run = |args: &[&str]| -> Output {
        repo.command(env!("CARGO_BIN_EXE_plangraph"))
            .arg("fast-checks")
            .args(args)
            .env("PATH", &path)
            .env("SOURCE", &repo.root)
            .env("COMMANDS", &commands)
            .env("FIXTURE_RUSTC", &rustc)
            .env("CARGO_HOME", repo.home.path())
            .env("PLANGRAPH_POOL_SLOTS", "2")
            .env(
                "PLANGRAPH_CARGO_TARGET_DIR",
                repo.home.path().join("target"),
            )
            .output()
            .unwrap()
    };
    let check = || run(&["--owned-worktree", "--merge-candidate"]);
    let admit = || run(&["--require-merge-candidate", &head]);
    assert_exit(&check(), 0);
    assert_exit(&admit(), 1);
    // The fixture checks file size through the same program name as the lane gate.
    write_executable(repo.home.path().join("bin/python3"), "#!/bin/sh\nexit 0\n");
    assert_exit(&run(&["--owned-worktree", "--lane", "--base", &base]), 0);
    let stale_lane = admit();
    assert_exit(&stale_lane, 1);
    assert!(
        String::from_utf8_lossy(&stale_lane.stderr).contains("stale lane gate"),
        "{stale_lane:?}"
    );
    assert_exit(&run(&["--owned-worktree", "--lane"]), 0);
    assert_exit(&admit(), 0);
    let receipt = fs::read_to_string(
        fast_check_stamp(&repo.root, &head)
            .unwrap()
            .with_extension("merge-candidate"),
    )
    .unwrap();
    let tree = repo.git(&["merge-tree", "--write-tree", &first_main, &head]);
    assert!(
        receipt.contains(&format!("main {first_main}\n")),
        "{receipt}"
    );
    assert!(receipt.contains(&format!("tree {tree}")), "{receipt}");
    assert_eq!(
        fs::read_to_string(repo.root.join("caller.rs")).unwrap(),
        "source edited during checks\n"
    );
    let ran = fs::read_to_string(&commands).unwrap();
    assert!(
        ran.lines()
            .any(|line| line.starts_with("fmt ") && line.contains("--check")),
        "{ran}"
    );
    assert!(
        ran.lines().any(|line| line.starts_with("clippy ")
            && line.contains("--workspace --all-targets -- -D warnings")),
        "{ran}"
    );
    assert!(
        ran.lines()
            .any(|line| line.starts_with("test ") && line.contains("--workspace --no-fail-fast")),
        "{ran}"
    );

    repo.git(&["checkout", "-q", "--force", "main"]);
    repo.write("api.rs", "pub fn renamed() {}\n");
    let main = repo.commit("rename API on main");
    repo.git(&["checkout", "-q", "main-fixture"]);

    let stale = admit();
    assert_exit(&stale, 1);
    assert!(
        String::from_utf8_lossy(&stale.stderr).contains("stale"),
        "{stale:?}"
    );
    repo.git(&["update-ref", "refs/remotes/origin/main", &main]);
    let red = check();
    assert_exit(&red, 1);
    assert!(
        String::from_utf8_lossy(&red.stderr).contains("cannot find function `original`"),
        "{red:?}"
    );
    let refusal = admit();
    assert_exit(&refusal, 1);
    assert!(
        String::from_utf8_lossy(&refusal.stderr).contains("cargo clippy"),
        "{refusal:?}"
    );
}

// The per-part checks of the landing train, run by the fast checks on a writer's head.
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
*build_examples.py*)
    test "$PG_DSN" = "$EXPECTED_DSN" || exit 3
    test -z "$PLANGRAPH_TEST_PG_DSN" || exit 5
    case "$PG_SCHEMA" in examples_*) ;; *) exit 4 ;; esac
    ! grep -q SystemExit tools/split/build_examples.py
    exit ;;
esac
! grep -q 'assert False' tests/test_spawner_import_guard.py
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
