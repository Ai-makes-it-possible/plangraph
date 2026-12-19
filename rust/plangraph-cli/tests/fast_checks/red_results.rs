use super::{fast_checks_with_fixture_target, fs, git};

/// An early Rust failure still runs pytest and records both failing nodes.
#[cfg(unix)]
#[test]
fn red_test_steps_report_every_failure_but_clippy_stops_the_tests() {
    use pg_worker_core::executable_test_support::write_script;
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let build = tempfile::tempdir().unwrap();
    git(root, &["init", "-q"]);
    fs::create_dir_all(root.join("tools")).unwrap();
    fs::write(root.join("tools/ci_select.py"), "").unwrap();
    for (path, text) in [
        ("rust/Cargo.toml", "[workspace]\nmembers = ['case']\n"),
        ("rust/case/Cargo.toml", "[package]\nname = 'case'\n"),
        ("rust/worker/Cargo.toml", "[package]\nname = 'pg-worker'\n"),
        (
            "rust/spikes/temporal-spike/Cargo.toml",
            "[package]\nname = 'temporal-spike'\n",
        ),
        ("rust/case/tests/red.rs", ""),
    ] {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    write_script(
        &bin,
        "python3",
        r#"#!/bin/sh
case "$1 $*" in
-I*) test -z "$NO_PYTEST";;
tools/ci_select.py*) echo rust=true; echo pytest=true;;
tools/affected_tests.py*--run*) echo 'FAILED tests/test_red.py::test_python'; exit 1;;
tools/affected_tests.py*) echo '{"tests": ["tests/test_spawner_import_guard.py"]}';;
esac
"#,
    );
    write_script(
        &bin,
        "cargo",
        r#"#!/bin/sh
case "$1" in
nextest) echo '{"rust-suites":{}}';;
metadata) printf '{"packages":[{"name":"case","manifest_path":"%s/case/Cargo.toml"}]}\n' "$PWD";;
clippy) test -z "$FAIL_CLIPPY";;
test)
    case " $* " in *' --no-fail-fast '*) ;; *) exit 4;; esac
    case " $* " in *' --no-run '*) exit 0;; esac
    echo 'test red_fixture ... FAILED'
    echo 'test result: FAILED. 0 passed; 1 failed'
    echo 'error: test failed, to rerun pass `-p case --test red`' >&2
    exit 1;;
esac
"#,
    );
    let run = |lint, no_pytest| {
        fast_checks_with_fixture_target(&build.path().join("target"))
            .current_dir(root)
            .args(["fast-checks", "--base", "HEAD"])
            .env(
                "PATH",
                std::env::join_paths(
                    std::iter::once(bin.clone())
                        .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
                )
                .unwrap(),
            )
            .env("FAIL_CLIPPY", lint)
            .env("NO_PYTEST", no_pytest)
            .env("PLANGRAPH_STATE_DIR", root.join("state"))
            .output()
            .unwrap()
    };
    git(root, &["add", "tools/ci_select.py"]);
    git(root, &["commit", "-qm", "base"]);
    let both = run("", "");
    let stdout = String::from_utf8_lossy(&both.stdout);
    let stderr = String::from_utf8_lossy(&both.stderr);
    assert!(
        stderr.contains("failed: case/integration/test, affected-tests"),
        "{both:?}"
    );
    assert!(stdout.contains("fast-checks red tests:\nrust case/test/red red_fixture\npytest tests/test_red.py::test_python"), "{both:?}");
    let lint = run("1", "");
    assert!(
        String::from_utf8_lossy(&lint.stderr).contains("failed: rust/clippy"),
        "{lint:?}"
    );
    assert!(
        !String::from_utf8_lossy(&lint.stdout).contains("red_fixture"),
        "{lint:?}"
    );
    let missing = run("", "1");
    let stderr = String::from_utf8_lossy(&missing.stderr);
    let stdout = String::from_utf8_lossy(&missing.stdout);
    assert!(
        stderr.contains("failed: case/integration/test, affected-tests"),
        "{missing:?}"
    );
    assert!(stderr.contains("pytest is unavailable"), "{missing:?}");
    assert!(
        stdout.ends_with("fast-checks red tests:\nrust case/test/red red_fixture\n"),
        "{missing:?}"
    );
}
