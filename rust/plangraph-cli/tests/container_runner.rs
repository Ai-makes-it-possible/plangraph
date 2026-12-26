#![cfg(target_os = "linux")]

use pg_worker_core::executable_test_support::write_private_executable;
use std::{
    fs,
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

const JIT: &str = "fixture-one-job-secret";
const PRIVATE: &str = r#"{"full_name":"owner/repository","private":true,"visibility":"private","allow_forking":false,"forks_count":0}"#;
const CONFIG: &str = r#"
repository = "owner/repository"
label = "disposable-ci"
runner_image = "fixture-runner:test"
proxy_image = "fixture-proxy:test"
memory = "512m"
processes = 64
cpus = 1.5
allowed_hosts = ["api.github.com", "pypi.org"]
"#;

const GH: &str = r#"#!/bin/sh
printf 'gh:%s\n' "$*" >> "$CALLS"
case "$*" in
  *generate-jitconfig*)
    if [ "$MODE" = gh-fails ]; then
      : > "$STATE/lost-registration"
      printf '%s\n' "$TEST_JIT"
      printf '%s\n' "$TEST_JIT" >&2
      exit 1
    fi
    while [ "$#" -gt 0 ]; do
      case "$1" in name=*) name=${1#name=};; esac
      shift
    done
    if [ "$MODE" = interrupt-post ]; then
      : > "$STATE/posting"
      /bin/sleep 1
    fi
    printf '{"runner":{"id":432,"name":"%s"},"encoded_jit_config":"%s"}\n' "$name" "$TEST_JIT"
    ;;
  *DELETE*)
    if [ "$MODE" = finish-once ]; then
      printf 'HTTP/2.0 404 Not Found\r\n\r\n'
      exit 1
    fi
    printf 'HTTP/2.0 204 No Content\r\n\r\n';;
  *actions/runners*)
    if [ -f "$STATE/lost-registration" ]; then printf '432\n'; fi;;
  *repos/owner/repository*)
    [ -f "$STATE/repository" ] || exit 1
    /bin/cat "$STATE/repository";;
  *) exit 19;;
esac
"#;

const DOCKER: &str = r#"#!/bin/sh
printf 'docker:%s\n' "$*" >> "$CALLS"
case "$1 $2" in
  'build --quiet') printf 'sha256:%064d\n' 0;;
  'container create')
    [ "$ACTIONS_RUNNER_INPUT_JITCONFIG" = "$TEST_JIT" ] || exit 17
    printf 'jit by environment\n' >> "$CALLS"
    if [ "$MODE" = docker-fails ]; then
      printf '%s\n' "$TEST_JIT"
      printf '%s\n' "$TEST_JIT" >&2
      exit 18
    fi
    ;;
  'container start')
    if [ "$MODE" = finish-once ]; then
      printf '{"full_name":"owner/repository","private":false,"visibility":"public","allow_forking":false,"forks_count":0}' > "$STATE/repository"
      exit 0
    fi
    : > "$STATE/started"
    exec /bin/sleep 30;;
  'container rm') /bin/rm -f "$STATE/started";;
esac
"#;

struct Fixture(tempfile::TempDir);

impl Fixture {
    /// Give the CLI a private directory and two fake command names.
    fn new(repo: Option<&str>, config: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        write_private_executable(dir.path().join("gh"), GH.as_bytes());
        write_private_executable(dir.path().join("docker"), DOCKER.as_bytes());
        fs::write(dir.path().join("runner.toml"), config).unwrap();
        if let Some(repo) = repo {
            fs::write(dir.path().join("repository"), repo).unwrap();
        }
        Self(dir)
    }

    /// Start the real CLI with exactly the test's fake tools.
    fn start(&self, mode: &str) -> Running {
        let dir = self.0.path();
        let child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["runner", "container", "serve", "--config"])
            .arg(dir.join("runner.toml"))
            .env_clear()
            .env("PATH", dir)
            .env("HOME", dir)
            .env("STATE", dir)
            .env("CALLS", dir.join("calls"))
            .env("MODE", mode)
            .env("TEST_JIT", JIT)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Running(Some(child))
    }

    /// Read only invocations, never the test credential.
    fn calls(&self) -> String {
        fs::read_to_string(self.0.path().join("calls")).unwrap_or_default()
    }
}

struct Running(Option<Child>);

impl Running {
    /// Bound every wait, including failure paths.
    fn wait_for(&mut self, mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !condition() {
            assert!(
                self.0.as_mut().unwrap().try_wait().unwrap().is_none(),
                "CLI exited early"
            );
            assert!(Instant::now() < deadline, "timed out waiting for fixture");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Exercise cleanup with a real SIGTERM to the top-level process.
    fn terminate(&self) {
        // SAFETY: this PID belongs to the spawned child, which we still own.
        assert_eq!(
            unsafe { libc::kill(self.0.as_ref().unwrap().id() as i32, libc::SIGTERM) },
            0
        );
    }

    /// Wait for the bounded test process and collect both of its output streams.
    fn finish(mut self) -> Output {
        let deadline = Instant::now() + Duration::from_secs(8);
        while self.0.as_mut().unwrap().try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "CLI did not exit");
            thread::sleep(Duration::from_millis(10));
        }
        self.0.take().unwrap().wait_with_output().unwrap()
    }
}

impl Drop for Running {
    /// Reap the fixture even when an assertion fails.
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Check that the repository policy fails closed before any JIT POST.
#[test]
fn refuses_public_fork_open_existing_forks_and_unreadable_repository() {
    for (answer, expected) in [
        (
            Some(PRIVATE.replace("\"private\":true", "\"private\":false")),
            "private",
        ),
        (
            Some(PRIVATE.replace("\"allow_forking\":false", "\"allow_forking\":true")),
            "fork",
        ),
        (
            Some(PRIVATE.replace("\"forks_count\":0", "\"forks_count\":1")),
            "fork",
        ),
        (
            Some(PRIVATE.replace("\"allow_forking\":false,", "")),
            "verify",
        ),
        (None, "verify"),
    ] {
        let f = Fixture::new(answer.as_deref(), CONFIG);
        let output = f.start("").finish();
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains(expected), "{error}");
        assert!(f.calls().contains("repos/owner/repository"));
        assert!(!f.calls().contains("generate-jitconfig"));
    }
}

/// Exercise the policy again after the first container completes.
#[test]
fn checks_repository_before_the_next_registration() {
    let f = Fixture::new(Some(PRIVATE), CONFIG);
    let output = f.start("finish-once").finish();
    assert!(!output.status.success());
    let calls = f.calls();
    assert_eq!(calls.matches("generate-jitconfig").count(), 1, "{calls}");
    assert_eq!(calls.matches("container start").count(), 1, "{calls}");
    assert_eq!(calls.matches("--paginate").count(), 1, "{calls}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("private"));
}

/// The Docker and GitHub invocations use one isolated runner and teardown in order.
#[test]
fn starts_one_hardened_container_and_cleans_up_on_sigterm() {
    let f = Fixture::new(Some(PRIVATE), CONFIG);
    let mut running = f.start("");
    running.wait_for(|| f.0.path().join("started").exists());
    let calls = f.calls();
    let create = calls
        .lines()
        .find(|line| line.starts_with("docker:container create"))
        .unwrap();
    for flag in [
        "--rm",
        "--cap-drop ALL",
        "--security-opt no-new-privileges",
        "--user runner",
        "--memory 512m",
        "--memory-swap 512m",
        "--pids-limit 64",
        "--cpus 1.5",
        "--cpu-shares 128",
        "--log-driver none",
        "--env https_proxy=http://proxy:3128",
        "--env ACTIONS_RUNNER_INPUT_JITCONFIG",
    ] {
        assert!(create.contains(flag), "{flag} missing from {create}");
    }
    for forbidden in [
        JIT,
        "--volume",
        "--mount",
        "--privileged",
        "docker.sock",
        "--use-api-socket",
    ] {
        assert!(!create.contains(forbidden), "{create}");
    }
    assert!(calls.contains("jit by environment"));
    assert_eq!(calls.matches("generate-jitconfig").count(), 1);
    assert_eq!(calls.matches("labels[]=").count(), 1);
    assert!(calls.contains("labels[]=disposable-ci"));
    assert!(calls.contains("--internal"));
    assert!(calls.contains("com.docker.network.bridge.gateway_mode_ipv4=isolated"));
    assert!(calls.contains("network connect --alias proxy"));
    assert_eq!(calls.matches("docker:build").count(), 2);
    running.terminate();
    let output = running.finish();
    assert!(output.status.success(), "{:?}", output);
    let calls = f.calls();
    let remove = calls.find("container rm --force").unwrap();
    let delete = calls.find("actions/runners/432").unwrap();
    assert!(remove < delete, "{calls}");
    assert_eq!(calls.matches("network rm").count(), 2);
    assert!(!f.0.path().join("started").exists());
}

/// Child stdout and stderr cannot print JIT credentials on either failure path.
#[test]
fn keeps_jit_out_of_errors_from_docker_and_github() {
    for (mode, failure) in [
        ("gh-fails", "GitHub JIT registration"),
        ("docker-fails", "create runner container"),
    ] {
        let f = Fixture::new(Some(PRIVATE), CONFIG);
        let mut running = f.start(mode);
        running.wait_for(|| f.calls().contains("actions/runners/432"));
        running.terminate();
        let output = running.finish();
        assert!(!String::from_utf8_lossy(&output.stdout).contains(JIT));
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!error.contains(JIT), "{error}");
        assert!(error.contains(failure), "{error}");
        assert!(!f.calls().contains(JIT));
        assert_eq!(f.calls().contains("--paginate"), mode == "gh-fails");
    }
}

/// A stop during the API request reclaims its runner without launching Docker.
#[test]
fn sigterm_during_registration_reclaims_the_returned_id() {
    let f = Fixture::new(Some(PRIVATE), CONFIG);
    let mut running = f.start("interrupt-post");
    running.wait_for(|| f.0.path().join("posting").exists());
    running.terminate();
    let output = running.finish();
    assert!(output.status.success(), "{output:?}");
    let calls = f.calls();
    assert!(calls.contains("actions/runners/432"), "{calls}");
    assert!(!calls.contains("container create"), "{calls}");
}

/// Accept only documented configuration keys and DNS names.
#[test]
fn refuses_unknown_fields_and_private_proxy_literals() {
    for (config, expected) in [
        (format!("{CONFIG}\nunknown = true"), "unknown field"),
        (
            CONFIG.replace("api.github.com", "10.0.0.1"),
            "allowed_hosts",
        ),
        (
            CONFIG.replace("api.github.com", "100.64.0.1"),
            "allowed_hosts",
        ),
        (CONFIG.replace("api.github.com", "[::1]"), "allowed_hosts"),
        (
            CONFIG.replace("api.github.com", "api.github.com\nhttp_access allow all"),
            "config",
        ),
    ] {
        let f = Fixture::new(Some(PRIVATE), &config);
        let output = f.start("").finish();
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains(expected), "{error}");
        assert!(f.calls().is_empty());
    }
}
