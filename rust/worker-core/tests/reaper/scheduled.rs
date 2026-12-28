//! Run the timer's exact command and verify its unit ordering.
use std::{
    fs,
    path::Path,
    process::{Command, ExitStatus},
};

/// Invoke the timer command with fixture state and its default report-only setting.
fn scheduled_pass(state: &Path, roots: &Path, pins: &Path) -> (ExitStatus, serde_json::Value) {
    let result = Command::new(env!("CARGO_BIN_EXE_pg-worktree-sweep"))
        .env("HOME", state)
        .env("XDG_CONFIG_HOME", state)
        .env("PG_PINS", pins)
        .env("PLANGRAPH_SPAWN_STATE", state)
        .env("PLANGRAPH_HAND_WRITER_ROOTS", roots)
        .env_remove("PLANGRAPH_HAND_WRITER_APPLY")
        .arg("--reap-hand-writers")
        .output()
        .unwrap();
    let summary = String::from_utf8(result.stdout).unwrap();
    let row =
        serde_json::from_str(summary.trim().strip_prefix("hand-writer-reap ").unwrap()).unwrap();
    (result.status, row)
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

/// A branch probe that fails on a broken checkout surfaces in JSON and the exit status.
#[test]
fn scheduled_hand_writer_reaper_reports_unavailable_branch_authority() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path();
    let pins = state.join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let roots = state.join("writers");
    let clone = roots.join("broken");
    fs::create_dir_all(&clone).unwrap();
    let output = pg_worker_core::git_test_support::command(&clone)
        .args(["init", "-b", "topic"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    fs::write(clone.join(".git/HEAD"), "invalid HEAD\n").unwrap();

    let (status, row) = scheduled_pass(state, &roots, &pins);
    assert!(!status.success(), "{row}");
    let error = row["error"].as_str().unwrap();
    assert!(
        error.starts_with(&format!(
            "{}: checkout branch unavailable:",
            clone.display()
        )),
        "{row}"
    );
    assert!(clone.exists(), "{row}");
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

#[cfg(target_os = "linux")]
mod idle_cargo {
    use super::*;
    use pg_worker_core::{cargo_cache, executable_test_support::write_ready_script};
    use serde_json::{json, Value};
    use std::{
        os::unix::fs::{MetadataExt as _, PermissionsExt as _},
        path::PathBuf,
        time::{Duration, SystemTime},
    };

    const TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by cargo.\n";

    struct Fixture {
        temp: tempfile::TempDir,
        state: PathBuf,
        tools: PathBuf,
    }

    impl Fixture {
        /// Isolate cleanup state, protections, and the process and pull readers.
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let state = temp.path().canonicalize().unwrap();
            let tools = state.join("tools");
            fs::create_dir(&tools).unwrap();
            fs::create_dir(state.join("plangraph")).unwrap();
            fs::write(state.join("plangraph/protected-projects.json"), "[]").unwrap();
            fs::write(state.join("pins.json"), "[]").unwrap();
            write_ready_script(
                &tools,
                "gh",
                "#!/bin/sh\nprintf '%s' '[{\"number\":1,\"state\":\"OPEN\",\"headRefOid\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"isCrossRepository\":false}]'\n",
            );
            Self { temp, state, tools }
        }

        /// Make a dirty writer clone with a locally committed topic and aged, ignored output.
        fn target(&self, name: &str) -> PathBuf {
            let clone = self.state.join("writers").join(name);
            fs::create_dir_all(&clone).unwrap();
            super::super::git(&clone, &["init", "-qb", "topic"]);
            fs::write(clone.join(".gitignore"), "/target/\n").unwrap();
            fs::write(clone.join("source"), "original").unwrap();
            super::super::git(&clone, &["add", "."]);
            super::super::git(&clone, &["commit", "-qm", "local commit"]);
            super::super::git(
                &clone,
                &[
                    "remote",
                    "add",
                    "origin",
                    "https://example.invalid/team/project.git",
                ],
            );
            fs::write(clone.join("source"), "dirty").unwrap();
            let target = clone.join("target");
            make_output(&target);
            target
        }

        /// Invoke the actual timer command, with a versioned reader reply.
        fn run(&self, rows: &Value, apply: bool) -> (ExitStatus, Value) {
            let encoded = rows.to_string();
            let reader = write_ready_script(
                &self.tools,
                "reader",
                &format!("#!/bin/sh\nprintf '%s' '{encoded}'\n"),
            );
            self.run_with_reader(&reader, apply)
        }

        /// Run with a reader that can change its observations between probes.
        fn run_with_reader(&self, reader: &Path, apply: bool) -> (ExitStatus, Value) {
            let path = std::env::var_os("PATH").unwrap();
            let dirs = std::iter::once(self.tools.clone()).chain(std::env::split_paths(&path));
            let output = Command::new(env!("CARGO_BIN_EXE_pg-worktree-sweep"))
                .current_dir(self.temp.path())
                .env("HOME", &self.state)
                .env("XDG_CONFIG_HOME", &self.state)
                .env_remove("XDG_STATE_HOME")
                .env_remove("XDG_DATA_HOME")
                .env("PATH", std::env::join_paths(dirs).unwrap())
                .env("PG_PINS", self.state.join("pins.json"))
                .env("PLANGRAPH_SPAWN_STATE", &self.state)
                .env("PLANGRAPH_HAND_WRITER_ROOTS", self.state.join("writers"))
                .env("PLANGRAPH_HAND_WRITER_APPLY", if apply { "1" } else { "0" })
                .env("PG_PROCESS_INVENTORY", "reader")
                .env("PG_PROCESS_CWD_READER", reader)
                .arg("--reap-hand-writers")
                .output()
                .unwrap();
            let stdout = std::str::from_utf8(&output.stdout).unwrap();
            let report =
                serde_json::from_str(stdout.trim().strip_prefix("hand-writer-reap ").unwrap())
                    .unwrap();
            (output.status, report)
        }
    }

    /// The allowed gap is an unreadable own PID in a completed version 2 reply.
    fn inventory(cwd: &Path) -> Value {
        json!({
            "version": 2,
            "cwds": [cwd.as_os_str().as_encoded_bytes()],
            "open_paths": [],
            "cargo_targets": [],
            "own_processes_complete": false,
            "unreadable_processes": {"42": "fixture", "43": "foreign"},
            "blocking_processes": ["42"],
            "foreign_unreadable_processes": ["43"]
        })
    }

    /// Create output that has received no writes in the scheduled idle window.
    fn make_output(target: &Path) {
        let debug = target.join("debug");
        fs::create_dir_all(&debug).unwrap();
        fs::write(target.join("CACHEDIR.TAG"), TAG).unwrap();
        fs::write(debug.join("artifact"), [7; 512]).unwrap();
        age(target, 7);
    }

    /// Set all output mtimes, including those of directory entries.
    fn age(path: &Path, hours: u64) {
        if path.is_dir() {
            for entry in fs::read_dir(path).unwrap() {
                age(&entry.unwrap().path(), hours);
            }
        }
        fs::File::open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(hours * 3600))
            .unwrap();
    }

    /// Preview every eligible path, then remove only the ignored output despite a process gap.
    #[test]
    fn scheduled_cargo_previews_every_path_and_removes_dirty_clones_output() {
        let fixture = Fixture::new();
        let targets: Vec<_> = (0..11)
            .map(|n| fixture.target(&format!("writer-{n}")))
            .collect();
        let rows = inventory(targets[0].parent().unwrap());
        let (status, preview) = fixture.run(&rows, false);
        assert!(status.success(), "{preview}");
        assert_eq!(preview["unreadable_own_processes"], 1, "{preview}");
        let proposed = preview["would_remove"].as_array().unwrap();
        for target in &targets {
            let prefix = format!("would remove {} bytes=", target.display());
            assert!(
                proposed.iter().any(|row| {
                    row.as_str()
                        .and_then(|row| row.strip_prefix(&prefix))
                        .is_some_and(|bytes| bytes.parse::<u64>().is_ok_and(|bytes| bytes > 0))
                }),
                "{preview}"
            );
            assert!(target.is_dir());
        }

        let (status, applied) = fixture.run(&rows, true);
        assert!(status.success(), "{applied}");
        for target in targets {
            assert!(!target.exists(), "{target:?}: {applied}");
            assert_eq!(
                fs::read_to_string(target.parent().unwrap().join("source")).unwrap(),
                "dirty"
            );
        }
    }

    /// Visible cwd, descriptors and arguments, old/empty/unfinished replies, and busy locks all keep output.
    #[test]
    fn scheduled_cargo_keeps_live_or_unsupported_inventory() {
        let fixture = Fixture::new();
        let target = fixture.target("writer");
        let artifact = target.join("debug/artifact");
        let bytes = artifact.as_os_str().as_encoded_bytes();
        for (field, value) in [
            ("cwds", json!([target.as_os_str().as_encoded_bytes()])),
            ("open_paths", json!([bytes])),
            ("absolute_arguments", json!([bytes])),
            ("unresolved_argument", json!(true)),
            ("version", json!(1)),
            ("own_processes_complete", Value::Null),
        ] {
            let mut rows = inventory(&fixture.state);
            rows[field] = value;
            let (_, report) = fixture.run(&rows, true);
            assert!(target.is_dir(), "{field}: {report}");
        }
        let empty = json!({"version":2,"cwds":[],"open_paths":[],"cargo_targets":[],"own_processes_complete":true});
        let (_, report) = fixture.run(&empty, true);
        assert!(target.is_dir(), "{report}");

        let rows = inventory(&fixture.state);
        {
            let _lock = cargo_cache::try_exclusive_lease(&target).unwrap().unwrap();
            let (_, report) = fixture.run(&rows, true);
            assert!(target.is_dir(), "{report}");
        }
        for lock in [
            target.join("debug/.cargo-lock"),
            target.join(".cargo-build-lock"),
        ] {
            let file = fs::File::create(&lock).unwrap();
            // SAFETY: The descriptor stays open until after the scheduled pass returns.
            assert_eq!(
                unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&file), libc::LOCK_EX) },
                0
            );
            age(&target, 7);
            let (_, report) = fixture.run(&rows, true);
            assert!(target.is_dir(), "{report}");
        }
    }

    /// Every keep boundary remains effective even with a complete argument-capable reader.
    #[test]
    fn scheduled_cargo_keeps_unverified_protected_and_recent_output() {
        let fixture = Fixture::new();
        let recent = fixture.target("recent");
        age(&recent, 3);
        let untagged = fixture.target("untagged");
        fs::write(untagged.join("CACHEDIR.TAG"), TAG.lines().next().unwrap()).unwrap();
        age(&untagged, 7);
        let tracked = fixture.target("tracked");
        super::super::git(
            tracked.parent().unwrap(),
            &["add", "-f", "target/debug/artifact"],
        );
        let tracked_root = fixture.target("tracked-root");
        let held = tracked_root.with_file_name("held");
        fs::rename(&tracked_root, &held).unwrap();
        fs::write(&tracked_root, "tracked file").unwrap();
        super::super::git(tracked_root.parent().unwrap(), &["add", "-f", "target"]);
        fs::remove_file(&tracked_root).unwrap();
        fs::rename(held, &tracked_root).unwrap();
        let unignored = fixture.target("unignored");
        fs::write(unignored.parent().unwrap().join(".gitignore"), "").unwrap();
        let local = fixture.target("local");
        let clone = local.parent().unwrap();
        super::super::git(clone, &["remote", "set-url", "origin", "../source"]);
        let linked = fixture.state.join("writers/linked");
        super::super::git(
            clone,
            &["worktree", "add", "-qb", "linked", linked.to_str().unwrap()],
        );
        make_output(&linked.join("target"));
        let protected = fixture.target("basic-analysis");
        let pinned = fixture.target("pinned");
        fs::write(fixture.state.join("pins.json"), json!([pinned]).to_string()).unwrap();
        let unit = fixture.target("unit");
        let units = fixture.state.join("systemd/user");
        fs::create_dir_all(&units).unwrap();
        fs::write(
            units.join("fixture.service"),
            format!("[Service]\nWorkingDirectory={}\n", unit.display()),
        )
        .unwrap();
        let (_, report) = fixture.run(&inventory(&fixture.state), true);
        for target in [
            recent,
            untagged,
            tracked,
            tracked_root,
            unignored,
            local,
            linked.join("target"),
            protected,
            pinned,
            unit,
        ] {
            assert!(target.is_dir(), "{target:?}: {report}");
        }
    }

    /// Use two hours below the sampled hold and six hours on a calm device.
    #[test]
    fn scheduled_cargo_shortens_the_age_at_the_sampled_hold() {
        let fixture = Fixture::new();
        let recent = fixture.target("recent");
        let eligible = fixture.target("eligible");
        age(&recent, 1);
        age(&eligible, 3);
        let rows = inventory(&fixture.state);
        let (_, calm) = fixture.run(&rows, true);
        assert!(recent.exists() && eligible.exists(), "{calm}");
        let device = fs::metadata(&eligible).unwrap().dev().to_string();
        fs::write(
            fixture.state.join("disk-build-pressure.json"),
            json!({"devices": { (device): {"at": 1, "free": 0, "held_since": 1, "alarm": true} }})
                .to_string(),
        )
        .unwrap();
        let (status, held) = fixture.run(&rows, true);
        assert!(
            status.success() && recent.exists() && !eligible.exists(),
            "{held}"
        );
    }

    /// Recover a receipt that already authorized deletion even after the Cargo tag was removed.
    #[test]
    fn scheduled_cargo_resumes_deleting_receipt() {
        let fixture = Fixture::new();
        let target = fixture.target("interrupted");
        let clone = target.parent().unwrap();
        let state = clone.join(".git/plangraph-output-reclaim");
        pg_worker_core::run::record_io::create_private_dir(&state).unwrap();
        let parked = state.join("output");
        let meta = fs::metadata(&target).unwrap();
        fs::rename(&target, &parked).unwrap();
        fs::remove_file(parked.join("CACHEDIR.TAG")).unwrap();
        fs::write(
            state.join("receipt.json"),
            json!({"original":"target","identity":[meta.dev(),meta.ino()],"deleting":true})
                .to_string(),
        )
        .unwrap();
        let (status, report) = fixture.run(&inventory(&fixture.state), true);
        assert!(status.success(), "{report}");
        assert!(!parked.exists(), "{report}");
        assert!(clone.join("source").is_file());
    }

    /// A newly visible argument into the vacant original path restores intact output.
    #[test]
    fn scheduled_cargo_restores_output_for_a_late_argument() {
        let fixture = Fixture::new();
        let target = fixture.target("writer");
        let idle = inventory(&fixture.state);
        let mut busy = idle.clone();
        busy["absolute_arguments"] =
            json!([target.join("debug/artifact").as_os_str().as_encoded_bytes()]);
        let reader = write_ready_script(&fixture.tools, "late-reader",
            &format!("#!/bin/sh\nif [ -d \"$HOME/writers/writer/.git/plangraph-output-reclaim/output\" ]; then\nprintf '%s' '{busy}'\nelse\nprintf '%s' '{idle}'\nfi\n"));
        let (status, report) = fixture.run_with_reader(&reader, true);
        assert!(status.success(), "{report}");
        assert!(target.join("debug/artifact").is_file(), "{report}");
        assert_eq!(report["kept_counts"]["live_process"], 1, "{report}");
    }

    /// A pin published during the last process scan still resolves before the rename.
    #[test]
    fn scheduled_cargo_keeps_a_late_symlink_pin() {
        let fixture = Fixture::new();
        let target = fixture.target("writer");
        let alias = fixture.state.join("pin-alias");
        std::os::unix::fs::symlink(target.join("debug"), &alias).unwrap();
        let pin = json!([alias]);
        let rows = inventory(&fixture.state);
        let reader = write_ready_script(
            &fixture.tools,
            "pin-reader",
            &format!(
                "#!/bin/sh\nif [ -f \"$HOME/first-scan\" ]; then\n  printf '%s' '{pin}' > \"$HOME/pins.json\"\nelse\n  touch \"$HOME/first-scan\"\nfi\nprintf '%s' '{rows}'\n"
            ),
        );
        let (status, report) = fixture.run_with_reader(&reader, true);
        assert!(status.success(), "{report}");
        assert!(alias.join("artifact").is_file(), "{report}");
        assert_eq!(report["kept_counts"]["pinned_run_or_unit"], 1, "{report}");
    }

    /// A regular file at an intermediate Cargo path does not hide valid sibling output.
    #[test]
    fn scheduled_cargo_skips_non_directory_target_parent() {
        let fixture = Fixture::new();
        let target = fixture.target("writer");
        let rust = target.with_file_name("rust");
        fs::write(&rust, "keep").unwrap();
        let (status, report) = fixture.run(&inventory(&fixture.state), true);
        assert!(status.success(), "{report}");
        assert_eq!(fs::read_to_string(rust).unwrap(), "keep");
        assert!(!target.exists(), "{report}");
    }

    /// Overflow keeps all output and still publishes the timer report.
    #[test]
    fn scheduled_cargo_reports_argument_overflow() {
        let fixture = Fixture::new();
        let target = fixture.target("writer");
        let mut rows = inventory(&fixture.state);
        rows["version"] = json!(1);
        rows["argument_overflow"] = json!(true);
        let reader = write_ready_script(
            &fixture.tools,
            "overflow-reader",
            &format!(
                "#!/bin/sh\n[ \"$PG_HYGIENE_ABSOLUTE_ARGUMENTS\" = \"$HOME/writers\" ] || exit 1\nprintf '%s' '{rows}'\n"
            ),
        );
        let (status, report) = fixture.run_with_reader(&reader, true);
        assert!(status.success(), "{report}");
        assert_eq!(report["kept_counts"]["argument_overflow"], 1, "{report}");
        assert_eq!(report["unreadable_own_processes"], 1, "{report}");
        assert_eq!(report["removal_count"], 0, "{report}");
        assert!(fixture.state.join("hand-writer-reap.json").is_file());
        assert!(target.join("debug/artifact").is_file());
    }

    /// An intact interrupted rename is undone even when the initial scan is busy.
    #[test]
    fn scheduled_cargo_restores_intact_output_with_an_initial_reference() {
        let fixture = Fixture::new();
        let target = fixture.target("interrupted");
        let state = target.with_file_name(".git/plangraph-output-reclaim");
        pg_worker_core::run::record_io::create_private_dir(&state).unwrap();
        let parked = state.join("output");
        let meta = fs::metadata(&target).unwrap();
        fs::rename(&target, &parked).unwrap();
        fs::write(
            state.join("receipt.json"),
            json!({"original":"target","identity":[meta.dev(),meta.ino()],"deleting":false})
                .to_string(),
        )
        .unwrap();
        let mut rows = inventory(&fixture.state);
        rows["absolute_arguments"] =
            json!([target.join("debug/artifact").as_os_str().as_encoded_bytes()]);
        let (status, report) = fixture.run(&rows, true);
        assert!(status.success(), "{report}");
        assert_eq!(fs::metadata(&target).unwrap().ino(), meta.ino());
        assert!(target.join("debug/artifact").is_file());
        assert!(!parked.exists(), "{report}");
        assert_eq!(report["removal_count"], 0, "{report}");
    }

    /// An unreadable candidate fails the service while an eligible sibling is still removed.
    #[test]
    fn scheduled_cargo_fails_for_unreadable_candidate_and_handles_siblings() {
        // SAFETY: geteuid takes no arguments.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let fixture = Fixture::new();
        let unreadable = fixture.target("unreadable");
        let debug = unreadable.join("debug");
        let permissions = fs::metadata(&debug).unwrap().permissions();
        fs::set_permissions(&debug, fs::Permissions::from_mode(0o000)).unwrap();
        let good = fixture.target("neighbor");
        let (status, report) = fixture.run(&inventory(&fixture.state), true);
        fs::set_permissions(&debug, permissions).unwrap();
        assert_eq!(status.code(), Some(1), "{report}");
        assert!(
            report["error"]
                .as_str()
                .unwrap()
                .contains("unreadable/target"),
            "{report}"
        );
        assert!(unreadable.is_dir() && !good.exists(), "{report}");
    }
}
