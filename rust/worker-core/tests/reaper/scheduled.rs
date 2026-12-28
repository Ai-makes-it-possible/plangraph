//! Run the timer's exact command and verify its unit ordering.
use std::{
    fs,
    path::Path,
    process::{Command, ExitStatus, Output},
};

/// Invoke the timer command with fixture state and its default report-only setting.
fn scheduled_command(state: &Path, roots: &Path, pins: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pg-worktree-sweep"));
    pg_worker_core::git_test_support::set_fixture_home(&mut command, state);
    command
        .env("HOME", state)
        .env("XDG_CONFIG_HOME", state)
        .env("PG_PINS", pins)
        .env("PLANGRAPH_SPAWN_STATE", state)
        .env("PLANGRAPH_HAND_WRITER_ROOTS", roots)
        .env_remove("PLANGRAPH_HAND_WRITER_APPLY")
        .arg("--reap-hand-writers");
    command
}

/// Read the scheduled command's single journal record.
fn summary(result: Output) -> (ExitStatus, serde_json::Value) {
    let summary = String::from_utf8(result.stdout).unwrap();
    let row =
        serde_json::from_str(summary.trim().strip_prefix("hand-writer-reap ").unwrap()).unwrap();
    (result.status, row)
}

/// Run with the environment normally provided by the user's service.
fn scheduled_pass(state: &Path, roots: &Path, pins: &Path) -> (ExitStatus, serde_json::Value) {
    summary(scheduled_command(state, roots, pins).output().unwrap())
}

/// Provide Git and no GitHub CLI on a service-sized PATH.
fn service_path(state: &Path) -> std::path::PathBuf {
    let tools = state.join("system-bin");
    fs::create_dir(&tools).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&path)
        .map(|path| path.join("git"))
        .find(|path| path.is_file())
        .unwrap();
    std::os::unix::fs::symlink(git, tools.join("git")).unwrap();
    tools
}

/// Lock contention skips a pass, while unavailable pins still fail the unit.
#[test]
fn scheduled_hand_writer_reaper_distinguishes_contention_from_missing_authority() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path();
    let pins = state.join("pins.json");
    fs::write(&pins, br#"["invalid-relative-pin"]"#).unwrap();
    let held = pg_worker_core::lockfile::try_lock(&state.join("automatic-reap.lock"))
        .unwrap()
        .unwrap();
    let (status, row) = scheduled_pass(state, state, &pins);
    assert!(status.success(), "{status}: {row}");
    assert!(row["error"].is_null(), "{row}");
    assert_eq!(row["kept"][0], "another automatic cleanup is running");
    drop(held);

    let (status, row) = scheduled_pass(state, state, &pins);
    assert!(!status.success(), "{status}: {row}");
    assert_eq!(row["error"], "pins must be absolute paths");
}

/// The service runs hand-writer cleanup as pre-start, followed by the approval report.
#[test]
fn scheduled_hand_writer_reaper_is_a_service_pre_start() {
    let unit = include_str!("../../../../deploy/systemd/pg-worktree-sweep.service");
    let commands: Vec<_> = unit
        .lines()
        .filter(|line| line.starts_with("ExecStart"))
        .collect();
    assert_eq!(commands.len(), 2);
    assert!(
        commands[0].starts_with("ExecStartPre=") && commands[0].ends_with(" --reap-hand-writers"),
        "{commands:?}"
    );
    assert!(
        commands[1].starts_with("ExecStart=") && commands[1].ends_with(" --reap"),
        "{commands:?}"
    );
}

/// An exit 128 between valid clones still leaves all three decisions in the journal.
#[test]
fn scheduled_hand_writer_reaper_reports_unavailable_branch_authority() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path();
    let pins = state.join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let roots = state.join("writers");
    let clone = roots.join("broken");
    fs::create_dir_all(&clone).unwrap();
    for name in ["a-good", "broken", "z-good"] {
        let tree = roots.join(name);
        fs::create_dir_all(&tree).unwrap();
        super::git(&tree, &["init", "-b", "topic"]);
        super::git(&tree, &["commit", "--allow-empty", "-m", "fixture"]);
    }
    let tools = service_path(state);
    fs::rename(tools.join("git"), tools.join("real-git")).unwrap();
    pg_worker_core::executable_test_support::write_ready_script(
        &tools,
        "git",
        "#!/bin/sh\ncase \"$PWD:$1\" in */broken:\"$PG_TEST_GIT_PROBE\") exit 128;; esac\nexec \"${0%/*}/real-git\" \"$@\"\n",
    );
    for (command, probe) in [("symbolic-ref", "branch"), ("rev-parse", "HEAD")] {
        let result = scheduled_command(state, &roots, &pins)
            .env("PATH", &tools)
            .env("PG_TEST_GIT_PROBE", command)
            .output()
            .unwrap();
        let (status, row) = summary(result);
        assert!(!status.success(), "{row}");
        let error = row["error"].as_str().unwrap();
        assert!(
            error.starts_with(&format!(
                "{}: checkout {probe} unavailable:",
                clone.display()
            )),
            "{row}"
        );
        if probe == "HEAD" {
            assert!(error.ends_with("git rev-parse: exit status: 128"), "{row}");
        }
        assert!(clone.exists(), "{row}");
        for name in ["a-good", "z-good"] {
            let kept = format!("{}: no origin remote", roots.join(name).display());
            assert!(row["kept"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row == &kept));
        }
    }
}

/// Detect a home-installed gh with the service PATH and emit each real outage only once.
#[test]
fn scheduled_hand_writer_reaper_reports_lookup_failures_once() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path();
    let pins = state.join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let tools = service_path(state);
    let roots = state.join("writers");
    let local = state.join(".local/bin");
    fs::create_dir_all(&local).unwrap();
    for name in ["first", "second", "local"] {
        let clone = roots.join(name);
        fs::create_dir_all(&clone).unwrap();
        super::git(&clone, &["init", "-b", "topic"]);
        super::git(&clone, &["commit", "--allow-empty", "-m", "fixture"]);
        let origin = if name == "local" {
            "../seed"
        } else {
            "https://example.invalid/team/repo.git"
        };
        super::git(&clone, &["remote", "add", "origin", origin]);
    }
    for (script, diagnostic) in [
        (None, "gh executable missing from PATH and ~/.local/bin"),
        (Some("exit 4"), "gh is not logged in or its credentials were rejected"),
        (Some("echo 'API rate limit exceeded' >&2; exit 1"), "GitHub API rate limit reached"),
        (Some("printf '%s' '[{\"number\":1,\"state\":\"OPEN\",\"headRefOid\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"isCrossRepository\":false}]'"), ""),
    ] {
        if let Some(script) = script {
            pg_worker_core::executable_test_support::write_ready_script(
                &local, "gh", &format!("#!/bin/sh\n{script}\n"),
            );
        }
        let result = scheduled_command(state, &roots, &pins)
            .env("PATH", &tools)
            .output()
            .unwrap();
        let (status, row) = summary(result);
        assert_eq!(status.success(), diagnostic.is_empty(), "{row}");
        assert_eq!(row["kept_counts"]["no_hosted_origin"], 1, "{row}");
        if diagnostic.is_empty() {
            assert_eq!(row["pull_lookup_failures"], serde_json::json!([]));
            assert_eq!(row["kept_counts"]["open_pr"], 2, "{row}");
        } else {
            assert_eq!(row["pull_lookup_failures"], serde_json::json!([diagnostic]), "{row}");
            assert_eq!(row["kept_counts"]["PR lookup unavailable"], 2, "{row}");
            assert_eq!(row.to_string().matches(diagnostic).count(), 1, "{row}");
        }
    }
}

/// Initial scheduled passes advertise report-only mode until explicitly enabled.
#[test]
fn scheduled_hand_writer_reaper_defaults_to_report_only() {
    for apply in [None, Some("yes"), Some("1")] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pg-worktree-sweep"));
        command
            .env_remove("PLANGRAPH_HAND_WRITER_ROOTS")
            .env_remove("PLANGRAPH_HAND_WRITER_APPLY")
            .arg("--reap-hand-writers");
        if let Some(value) = apply {
            command.env("PLANGRAPH_HAND_WRITER_APPLY", value);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let summary = String::from_utf8(output.stdout).unwrap();
        let row: serde_json::Value =
            serde_json::from_str(summary.trim().strip_prefix("hand-writer-reap ").unwrap())
                .unwrap();
        assert_eq!(row["report_only"], apply != Some("1"), "{row}");
        assert_eq!(row["would_remove"], serde_json::json!([]), "{row}");
    }
}
