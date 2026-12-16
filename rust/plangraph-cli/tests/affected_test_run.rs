#![cfg(target_os = "linux")]

#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const CLI: &str = env!("CARGO_BIN_EXE_plangraph");

fn executable(path: &Path, script: &str) {
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

struct Fixture {
    home: tempfile::TempDir,
    root: PathBuf,
    driver: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("checkout");
        fs::create_dir_all(root.join("tests")).unwrap();
        fs::create_dir(root.join("rust")).unwrap();
        fs::write(
            root.join("tests/test_fixture.py"),
            "def test_fixture(): pass\n",
        )
        .unwrap();
        let driver = home.path().join("pytest-driver");
        executable(
            &driver,
            r#"#!/bin/sh
case "$1" in
  -c)
    if [ "$2" = "fixture-reference" ]; then
      printf '%s\n' "$PG_DSN" > "$FIXTURE/authorized"
      [ -z "${PGHOSTADDR:-}" ] || exit 3
      exit "${PROBE_CODE:-0}"
    fi
    exit 0 ;;
  tests/_spawnd.py)
    printf '%s\n' "$2" > "$FIXTURE/stage"
    touch "$2"
    exit 0 ;;
esac
case "${RUN_MODE:-pass}" in
  hang)
    setsid sleep 60 &
    echo $! > "$FIXTURE/test-pid"
    wait ;;
esac
printf '%s\n' "$@" >> "$FIXTURE/test-args"
printf '%s\n' "$PYTHONPATH" > "$FIXTURE/pythonpath"
printf '%s\n' "${GIT_DIR:-}" > "$FIXTURE/gitdir"
printf '%s\n' "${GIT_FUTURE_BINDING:-}${GIT_NAMESPACE:-}${GIT_CEILING_DIRECTORIES:-}${GIT_DISCOVERY_ACROSS_FILESYSTEM:-}${GIT_CONFIG_FUTURE:-}${git_config_future:-}" > "$FIXTURE/git-extra"
printf '%s\n' "${GIT_SSH_COMMAND:-}" > "$FIXTURE/ssh"
if [ -n "${PLANGRAPH_TEST_FLEET_SPAWND:-}" ]; then
  printf '%s\n' "$PLANGRAPH_TEST_FLEET_SPAWND" > "$FIXTURE/fleet"
fi
if [ -n "${PG_KEEPER_BACKEND:-}" ]; then
  printf '%s\n' "$PG_KEEPER_BACKEND" > "$FIXTURE/backend"
fi
outcome="${RUN_MODE:-passed}"
if [ "$outcome" = "failed-primary" ]; then
  if [ -z "${PG_KEEPER_BACKEND:-}" ]; then outcome="failed"; else outcome="passed"; fi
fi
if [ -n "${AFFECTED_OUTCOMES:-}" ]; then
  printf '{"workers":false,"outcomes":{"tests/test_fixture.py::test_fixture":"%s"}}\n' "$outcome" > "$AFFECTED_OUTCOMES"
fi
if [ "$outcome" = "failed" ]; then exit 1; fi
"#,
        );
        Self { home, root, driver }
    }

    fn request(&self) -> Value {
        json!({
            "root": self.root, "python": self.driver, "tests": ["tests/test_fixture.py"],
            "postgres_tests": [], "outcome_plugin": "", "postgres_probe": "fixture-reference",
            "local": true, "require_tests": false, "collect_only": false, "skip_postgres": false,
            "fleet_spawnd_prebuilt": false, "loud": false, "maxfail": 0, "workers": "0", "xdist": true,
        })
    }

    fn command(&self) -> Command {
        let mut command = Command::new(CLI);
        command
            .arg("affected-test-run")
            .env("FIXTURE", self.home.path())
            .env("PLANGRAPH_SPAWN_STATE", self.home.path().join("state"))
            .env_remove("PLANGRAPH_MCP_OWNER_RECORD")
            .env_remove("PLANGRAPH_TEST_PG_DSN")
            .env_remove("PG_AFFECTED_TIMEOUT_SECONDS")
            .env("PG_AFFECTED_SINGLE_ATTEMPT", "1");
        command
    }

    fn run(&self, command: &mut Command, request: &Value) -> Output {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(request).unwrap())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.home.path().join(path)).unwrap()
    }
}

#[test]
fn standalone_affected_timeout_reaps_a_detached_test_and_preserves_a_sibling() {
    let fixture = Fixture::new();
    let mut sibling = Command::new("sleep").arg("60").spawn().unwrap();
    let started = Instant::now();
    let mut command = fixture.command();
    command
        .env("RUN_MODE", "hang")
        .env("PG_AFFECTED_TIMEOUT_SECONDS", "2");
    let output = fixture.run(&mut command, &fixture.request());
    let sibling_live = sibling.try_wait().unwrap().is_none();
    let _ = sibling.kill();
    let _ = sibling.wait();
    let pid = fixture.read("test-pid");
    assert!(sibling_live);
    assert!(!Path::new("/proc").join(pid.trim()).exists());
    assert_eq!(output.status.code(), Some(124), "{output:?}");
    assert!(started.elapsed() < Duration::from_secs(15));
    assert!(
        String::from_utf8_lossy(&output.stdout).ends_with("AFFECTED rc=124 batches=0 failed=1\n")
    );
}

#[test]
fn passes_explicit_pytest_arguments_and_scrubs_caller_git_bindings() {
    let fixture = Fixture::new();
    let mut request = fixture.request();
    request["maxfail"] = json!(2);
    request["workers"] = json!("4");
    let mut command = fixture.command();
    let git_tools = fixture.home.path().join("git-tools");
    fs::create_dir(&git_tools).unwrap();
    executable(
        &git_tools.join("git"),
        "#!/bin/sh\ntest \"$*\" = 'rev-parse --local-env-vars' || exit 1\nprintf '%s\\n' GIT_DIR GIT_FUTURE_BINDING\n",
    );
    let path = std::env::join_paths(
        [git_tools]
            .into_iter()
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    command
        .env("GIT_DIR", fixture.home.path().join("foreign"))
        .env("GIT_NAMESPACE", "fixture")
        .env("GIT_CEILING_DIRECTORIES", "fixture")
        .env("GIT_DISCOVERY_ACROSS_FILESYSTEM", "1")
        .env("GIT_FUTURE_BINDING", "fixture")
        .env("GIT_CONFIG_FUTURE", "fixture")
        .env("git_config_future", "fixture")
        .env("GIT_SSH_COMMAND", "preserved")
        .env("PATH", path)
        .env("PYTHONPATH", fixture.home.path());
    let output = fixture.run(&mut command, &request);
    assert!(output.status.success(), "{output:?}");
    let args = fixture.read("test-args");
    assert!(args.contains("-n\n4\n--dist\nloadgroup\n"));
    assert!(args.contains("--maxfail\n2\n"));
    assert!(args.contains("--basetemp\n"));
    assert!(args.contains("tests/test_fixture.py"));
    assert!(fixture.read("gitdir").trim().is_empty());
    assert!(fixture.read("git-extra").trim().is_empty());
    assert_eq!(fixture.read("ssh").trim(), "preserved");
    let path = fixture.read("pythonpath");
    assert!(path.trim().ends_with(&format!(
        "{}:{}",
        fixture.root.join("src").display(),
        fixture.home.path().display()
    )));
}

#[test]
fn setup_boundary_rejects_missing_cargo_for_placement_before_launching_tests() {
    let fixture = Fixture::new();
    let mut request = fixture.request();
    request["tests"] = json!(["tests/test_placement_example.py"]);
    let cargo_home = fixture.home.path().join("cargo-home");
    fs::create_dir_all(cargo_home.join("bin")).unwrap();
    let check = || {
        fixture.run(
            fixture
                .command()
                .env("HOME", fixture.home.path())
                .env("PATH", fixture.home.path())
                .env("CARGO_HOME", &cargo_home),
            &request,
        )
    };
    let without = check();
    assert_eq!(without.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&without.stderr)
        .contains("CARGO FAIL: cargo is required for selected placement tests"));
    executable(&cargo_home.join("bin/cargo"), "#!/bin/sh\nexit 0\n");
    let with = check();
    assert_eq!(with.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&with.stderr);
    assert!(
        stderr.contains("FAIL test-env: cannot discover Git repository bindings"),
        "{stderr}"
    );
    assert!(!stderr.contains("CARGO FAIL"));
    assert!(!fixture.home.path().join("test-args").exists());
}

#[test]
fn fleet_build_precedes_pytest_and_blocks_it_on_build_failure() {
    for code in [0, 1] {
        let fixture = Fixture::new();
        let tools = fixture.home.path().join("tools");
        fs::create_dir(&tools).unwrap();
        executable(
            &tools.join("cargo"),
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$FIXTURE/build\"\nexit \"$BUILD_CODE\"\n",
        );
        let mut request = fixture.request();
        request["tests"] = json!(["tests/test_fleet_snapshot.py"]);
        let mut command = fixture.command();
        let path = std::env::join_paths(
            [tools]
                .into_iter()
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        command
            .env("PATH", path)
            .env("BUILD_CODE", code.to_string());
        let output = fixture.run(&mut command, &request);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert_eq!(fixture.read("build"), "build\n--locked\n-p\npg-spawnd\n");
        if code == 0 {
            assert_eq!(fixture.read("stage"), fixture.read("fleet"));
        } else {
            assert!(!fixture.home.path().join("test-args").exists());
        }
    }
}

#[test]
fn require_tests_needs_positive_execution() {
    for (mode, expected) in [("passed", 0), ("skipped", 1)] {
        let fixture = Fixture::new();
        let mut request = fixture.request();
        request["require_tests"] = json!(true);
        let output = fixture.run(fixture.command().env("RUN_MODE", mode), &request);
        assert_eq!(output.status.code(), Some(expected), "{output:?}");
    }
}

#[test]
fn postgres_uses_only_the_explicit_test_dsn_and_keeps_the_first_batch_failure() {
    let fixture = Fixture::new();
    let mut request = fixture.request();
    request["tests"] = json!(["tests/test_fixture.py", "tests/test_keeper_fixture.py"]);
    request["postgres_tests"] = json!(["tests/test_keeper_fixture.py"]);
    let dsn = "postgresql://tester@fixture.invalid/keeper";
    let output = fixture.run(
        fixture
            .command()
            .env("PLANGRAPH_TEST_PG_DSN", dsn)
            .env("PG_DSN", "postgresql:///ignored")
            .env("PGHOSTADDR", "127.0.0.99"),
        &request,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fixture.read("authorized").trim(), dsn);
    assert_eq!(fixture.read("backend").trim(), "postgres");
    assert!(String::from_utf8_lossy(&output.stdout).ends_with("AFFECTED rc=0 batches=2 failed=0\n"));
    let red = fixture.run(
        fixture
            .command()
            .env("PLANGRAPH_TEST_PG_DSN", dsn)
            .env("RUN_MODE", "failed-primary"),
        &request,
    );
    assert_eq!(red.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&red.stdout).ends_with("AFFECTED rc=1 batches=2 failed=1\n"));
    let rejected = fixture.run(
        fixture
            .command()
            .env("PLANGRAPH_TEST_PG_DSN", dsn)
            .env("PROBE_CODE", "2"),
        &request,
    );
    let stdout = String::from_utf8_lossy(&rejected.stdout);
    assert_eq!(rejected.status.code(), Some(1));
    assert!(stdout.contains("test DSN requires explicit host and database"));
    assert!(stdout.ends_with("AFFECTED rc=1 batches=2 failed=1\n"));
}

#[test]
fn python_compatibility_entry_runs_full_and_collection_only_plans() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.root.join("src")).unwrap();
    fs::write(
        fixture.root.join("src/pytest.py"),
        "import json, os\nif __name__ == '__main__' and os.environ.get('AFFECTED_OUTCOMES'):\n    with open(os.environ['AFFECTED_OUTCOMES'], 'w') as output:\n        json.dump({'workers': False, 'outcomes': {'test::fixture': 'passed'}}, output)\n",
    ).unwrap();
    let selector = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/affected_tests.py");
    for (extra, final_line) in [
        (vec![], "AFFECTED rc=0 batches=1 failed=0\n"),
        (vec!["--base", ""], "AFFECTED rc=0 batches=1 failed=0\n"),
        (vec!["--collect-only"], "AFFECTED rc=0 batches=0 failed=0\n"),
    ] {
        let output = test_python::command()
            .arg(&selector)
            .arg("--root")
            .arg(&fixture.root)
            .args(["--full", "--run", "-n", "0"])
            .args(extra)
            .env("PG_AFFECTED_RUNNER", CLI)
            .env("PLANGRAPH_SPAWN_STATE", fixture.home.path().join("state"))
            .env_remove("PLANGRAPH_MCP_OWNER_RECORD")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{output:?}");
        assert!(stdout.starts_with("{\"tests\": [\"tests\"],"));
        assert!(stdout.ends_with(final_line), "{stdout}");
        assert_eq!(stdout.matches("AFFECTED rc=").count(), 1);
    }
}

#[test]
fn a_scratch_setup_error_still_ends_with_a_nonzero_result_line() {
    let fixture = Fixture::new();
    let output = fixture.run(
        fixture
            .command()
            .env("TMPDIR", fixture.home.path().join("missing")),
        &fixture.request(),
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stdout).ends_with("AFFECTED rc=1 batches=0 failed=1\n"));
}

#[test]
fn disposable_postgres_has_a_private_socket_and_stops_with_the_batch() {
    let fixture = Fixture::new();
    let tools = fixture.home.path().join("pg-bin");
    fs::create_dir(&tools).unwrap();
    for name in ["initdb", "createdb"] {
        executable(&tools.join(name), "#!/bin/sh\nexit 0\n");
    }
    executable(
        &tools.join("pg_isready"),
        "#!/bin/sh\ntest -s \"$FIXTURE/postgres-pid\"\n",
    );
    executable(
        &tools.join("postgres"),
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$FIXTURE/postgres-args\"\necho $$ > \"$FIXTURE/postgres-pid\"\nexec sleep 60\n",
    );
    let mut request = fixture.request();
    request["tests"] = json!(["tests/test_keeper_fixture.py"]);
    request["postgres_tests"] = json!(["tests/test_keeper_fixture.py"]);
    let output = fixture.run(
        fixture
            .command()
            .env("PG_BIN", &tools)
            .env("PG_DSN", "postgresql:///ignored"),
        &request,
    );
    assert!(output.status.success(), "{output:?}");
    assert!(fixture
        .read("authorized")
        .starts_with("postgresql://postgres@/keeper?host=%2F"));
    let args = fixture.read("postgres-args");
    assert!(args.contains("-c\nlisten_addresses=\n-k\n"));
    assert!(!Path::new(args.lines().last().unwrap()).exists());
    let pid = fixture.read("postgres-pid");
    assert!(!Path::new("/proc").join(pid.trim()).exists());
}
