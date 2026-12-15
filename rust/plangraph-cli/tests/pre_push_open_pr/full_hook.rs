//! Run the full hook with the CLI installed and a hermetic preflight fixture.
use super::{test_python, write_ready_script, Fixture, Output, Path};
use std::io::Write;
use std::process::Stdio;

/// Prepare a received push record and run the repository's trusted hook.
fn run_hook(fixture: &Fixture, remote_ref: &str, head: &str, extra_env: &[(&str, &str)]) -> Output {
    let repo = fixture.dir.path();
    let bin = repo.join("bin");
    write_ready_script(&bin, "gh", "#!/bin/sh\nexit 1\n");
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let hook = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/hooks/pre-push");
    let mut child = test_python::command()
        .current_dir(repo)
        .env_clear()
        .env("PATH", path)
        .env("HOME", repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .envs(extra_env.iter().copied())
        .args([
            "-c",
            "import runpy,sys; hook = runpy.run_path(sys.argv[1]); hook['main'].__globals__['hook_checkout_status'] = lambda: 0; raise SystemExit(hook['main']())",
        ])
        .arg(hook)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{remote_ref} {head} {remote_ref} {}",
        fixture.base,
    )
    .unwrap();
    child.wait_with_output().unwrap()
}

/// A lane push that passes the open-PR check still needs its receipt.
#[test]
fn test_the_old_unstamped_flag_no_longer_bypasses_the_receipt() {
    let fixture = Fixture::new();
    let output = run_hook(
        &fixture,
        "refs/heads/lane/topic",
        &fixture.head,
        &[
            ("PG_LANE_PUSH_UNSTAMPED", "1"),
            ("PLANGRAPH_WRITER_LAUNCH_BASE", &fixture.head),
        ],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("no green fast-checks receipt"), "{stderr}");
}

/// The hook refuses main if preflight is missing or the lane-only skip flag is set.
#[test]
fn test_missing_preflight_main() {
    let fixture = Fixture::new();
    for (env, diagnostic) in [
        (
            &[][..],
            "pre-push: tools/preflight.py missing: push refused",
        ),
        (
            &[("PREFLIGHT_SKIP", "1")][..],
            "pre-push: PREFLIGHT_SKIP=1 is not allowed for refs/heads/main: push refused",
        ),
    ] {
        let output = run_hook(&fixture, "refs/heads/main", &fixture.base, env);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{stderr}");
        assert_eq!(
            stderr.lines().filter(|line| *line == diagnostic).count(),
            1,
            "{stderr}"
        );
    }
}

/// An explicitly empty state-dir setting uses the same local refusal log as an unset one.
#[test]
fn test_refusal_record_treats_an_empty_state_dir_as_unset() {
    let fixture = Fixture::new();
    let output = run_hook(
        &fixture,
        "refs/heads/main",
        &fixture.base,
        &[("PLANGRAPH_STATE_DIR", "")],
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = fixture
        .dir
        .path()
        .join(".local/state/plangraph/pre-push-refusals.jsonl");
    assert!(std::fs::read_to_string(log)
        .unwrap()
        .contains("preflight.py missing"));
}
