use super::*;

#[path = "proc_scope.rs"]
mod proc_scope;

/// Write the service settings file and provide complete process evidence for the CLI.
fn invalid_settings(home: &Path, writers: &Path) -> (PathBuf, PathBuf) {
    let config = home.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    let settings = config.join("hand-writer-reaper.env");
    fs::write(
        &settings,
        [
            b"PLANGRAPH_HAND_WRITER_ROOTS=".as_slice(),
            writers.as_os_str().as_encoded_bytes(),
            b"\n\xff",
        ]
        .concat(),
    )
    .unwrap();
    let inventory = serde_json::json!({
        "version": 1, "cwds": [home.as_os_str().as_encoded_bytes()],
        "open_paths": [], "cargo_targets": [], "own_processes_complete": true
    });
    let reader = pg_worker_core::executable_test_support::write_script(
        home,
        "reader",
        &format!("#!/bin/sh\nprintf '%s' '{inventory}'\n"),
    );
    (settings, reader)
}

/// Check the settings error through the report emitted by the real process.
fn settings_failure(output: &std::process::Output) -> serde_json::Value {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = support::printed_report(output);
    assert!(report["error"]
        .as_str()
        .unwrap()
        .contains("hand-writer settings unavailable"));
    report
}

/// Only a successful preview can release a subsequent applying pass.
#[test]
fn invalid_writer_settings_do_not_release_deletion() {
    let (tmp, repo, roots) = fixture();
    let home = tmp.path();
    let target = aged_rust_target(&roots.join("clean"), 8192);
    let (settings, reader) = invalid_settings(home, &home.join("writers"));
    let state = home.join("state");
    let receipt = state.join("disk-hygiene-delete-preview.json");
    let mut apply = pressure_cli(home, &repo, &roots, &reader, "state", "--apply");
    fs::remove_file(&receipt).unwrap();

    let failed = run_pressure_cli(home, &repo, &roots, &reader, "state", "--dry-run");
    settings_failure(&failed);
    assert!(!receipt.exists(), "a failed preview released deletion");

    fs::remove_file(settings).unwrap();
    let report = support::successful_report(&support::capture(&mut apply));
    assert_eq!(report["dry_run"], true, "{report:?}");
    assert!(target.is_dir(), "{report:?}");
    assert!(receipt.is_file(), "{report:?}");
}

/// A configured writer checkout passed as --repo cannot become ordinary output on error.
#[test]
fn invalid_writer_settings_do_not_reclaim_the_repo_target() {
    let (tmp, repo, roots) = fixture();
    let home = tmp.path();
    let writers = home.join("writers");
    let clone = writers.join("clone");
    let target = support::idle_writer_target(&repo, &clone);
    let (_, reader) = invalid_settings(home, &writers);

    let applied = run_pressure_cli(home, &clone, &roots, &reader, "state", "--apply");
    let report = settings_failure(&applied);
    assert!(target.is_dir(), "{report:?}");
    assert_eq!(report["freed_bytes"], 0, "{report:?}");
}

/// A settings error fences reclamation even when writer roots and opt-in are in the environment.
#[test]
fn invalid_writer_settings_keep_writer_output_and_ordinary_caches() {
    let (tmp, repo, roots) = fixture();
    let home = tmp.path();
    let writers = home.join("writers");
    let writer = support::idle_writer_target(&repo, &writers.join("clone"));
    let ordinary = aged_rust_target(&roots.join("clean"), 8192);
    let (settings, reader) = invalid_settings(home, &writers);
    fs::write(settings, "invalid\n").unwrap();

    let mut command = pressure_cli(home, &repo, &roots, &reader, "state", "--apply");
    command
        .env("PLANGRAPH_HAND_WRITER_ROOTS", &writers)
        .env("PLANGRAPH_HAND_WRITER_APPLY", "1");
    let report = settings_failure(&support::capture(&mut command));
    assert!(writer.is_dir(), "{report:?}");
    assert!(ordinary.is_dir(), "{report:?}");
    assert_eq!(report["freed_bytes"], 0, "{report:?}");
    assert!(
        report["stage_durations"].as_object().unwrap().is_empty(),
        "{report:?}"
    );
}

/// Configure drives through the host profile read by the actual CLI.
fn drive_profile(home: &Path, repo: &Path, drives: &str) {
    let config = home.join(".config/plangraph");
    let profiles = repo.join("configuration/hosts");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&profiles).unwrap();
    fs::write(
        config.join("hosts.json"),
        serde_json::json!({"self": "fixture", "hosts": [{
            "id": "fixture", "repos": {"plangraph": {"root": repo}}
        }]})
        .to_string(),
    )
    .unwrap();
    fs::write(
        profiles.join("fixture.toml"),
        format!("host = \"fixture\"\n{drives}"),
    )
    .unwrap();
}

/// An offline configured drive fails the pass while unrelated ordinary cleanup proceeds.
#[test]
fn review_offline_configured_drive_keeps_ordinary_cleanup_running() {
    let (fixture, repo, roots) = fixture();
    let home = fixture.path();
    let target = aged_rust_target(&roots.join("clean"), 8192);
    let offline = home.join("offline-drive");
    drive_profile(
        home,
        &repo,
        &format!(
            r#"
[[drives]]
path = "{}"
roles = ["cache"]
order = 1
cleanup_free_gb = 11
"#,
            offline.display()
        ),
    );
    let reader = pg_worker_core::executable_test_support::write_script(
        home,
        "reader",
        "#!/bin/sh\nprintf '%s' '{\"version\":1,\"cwds\":[],\"open_paths\":[],\"cargo_targets\":[],\"own_processes_complete\":true}'\n",
    );
    let output = run_pressure_cli(home, &repo, &roots, &reader, "state", "--apply");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = support::printed_report(&output);
    assert_eq!(report["alarm"], true, "{report:?}");
    assert!(
        report["error"]
            .as_str()
            .unwrap()
            .contains("outer free space unavailable"),
        "{report:?}"
    );
    assert!(
        report["kept"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["path"] == offline.to_str().unwrap()
                && row["reason"] == "drive_size_unavailable"),
        "{report:?}"
    );
    assert!(!target.exists(), "{report:?}");
}

/// Prepare an isolated applying CLI against a fresh target on the configured mount.
fn outer_drive_apply_fixture(mount: &Path, output: &Path) -> (tempfile::TempDir, Command, PathBuf) {
    let (fixture, repo, roots) = fixture();
    let home = fixture.path();
    let target = output.join("cargo-target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("artifact"), [0x5a; 4096]).unwrap();
    let cleanup = pg_worker_core::disk_runtime::disk_space(mount)
        .unwrap()
        .total
        / (1 << 30)
        + 1;
    drive_profile(
        home,
        &repo,
        &format!(
            r#"
[[drives]]
path = "{}"
roles = ["cache"]
order = 1
cleanup_free_gb = {cleanup}
"#,
            mount.display()
        ),
    );
    let state = home.join("state");
    let pins = home.join("pins.json");
    let scratch = home.join("scratch");
    fs::write(&pins, "[]").unwrap();
    fs::create_dir(&scratch).unwrap();
    let mut command = hygiene_command(home);
    release_fixture(&mut command, &state);
    command
        .args([
            "--apply",
            "--alarm-free-bytes",
            "1",
            "--cleanup-free-bytes",
            "2",
            "--repo",
        ])
        .arg(&repo)
        .arg("--root")
        .arg(&roots)
        .arg("--pins")
        .arg(pins)
        .arg("--tmp-root")
        .arg(scratch)
        .arg("--state")
        .arg(state)
        .env("PLANGRAPH_CARGO_TARGET_DIR", &target);
    (fixture, command, target)
}

/// The CLI clears a fresh idle target with verified foreign inventory gaps and keeps visible references.
#[test]
fn review_apply_pass_clears_idle_outer_drive_target() {
    let Some((mount, output)) = support::mounted_hygiene_fixture() else {
        return;
    };
    let (fixture, mut command, target) = outer_drive_apply_fixture(mount, output.path());
    let home = fixture.path();
    for busy in [true, false] {
        let inventory = serde_json::json!({
            "version": 1, "cwds": [home.as_os_str().as_encoded_bytes()],
            "open_paths": busy.then(|| target.join("artifact").into_os_string().into_encoded_bytes())
                .into_iter().collect::<Vec<_>>(),
            "cargo_targets": [], "own_processes_complete": true,
            "unreadable_processes": {"1": "fixture"}, "foreign_unreadable_processes": ["1"]
        });
        let reader = pg_worker_core::executable_test_support::write_script(
            home,
            if busy { "busy-reader" } else { "idle-reader" },
            &format!("#!/bin/sh\nprintf '%s' '{inventory}'\n"),
        );
        command
            .env("PG_PROCESS_INVENTORY", "reader")
            .env("PG_PROCESS_CWD_READER", reader);
        let report = support::successful_report(&support::capture(&mut command));
        assert_eq!(report["unreadable_processes"]["1"], "fixture");
        assert_eq!(target.exists(), busy, "{report:?}");
        assert_eq!(removed_under_outer_pressure(&report), !busy, "{report:?}");
    }
}

/// An apply pass reports unreadable owners and reclaims output with complete idle evidence.
#[test]
#[serial_test::serial(live_hygiene_inventory)]
fn review_real_proc_pass_clears_idle_outer_drive_target() {
    use pg_worker_core::disk_runtime::{
        hygiene_cleanup_references, test_support::set_command_reader,
    };

    let Some((mount, output)) = support::mounted_hygiene_fixture() else {
        return;
    };
    let (fixture, mut command, target) = outer_drive_apply_fixture(mount, output.path());
    let home = fixture.path();
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        support::with_unreadable_proc(CARGO_FIXTURE, &target.join("artifact"), |pid| {
            let report = support::successful_report(&support::capture(&mut command));
            assert_eq!(report["dry_run"], false, "{report:?}");
            assert_eq!(report["unreadable_processes"][pid.to_string()], "cargo");
            assert!(target.join("artifact").is_file(), "{report:?}");
            assert!(!removed_under_outer_pressure(&report), "{report:?}");
        });
    }

    let artifact = fs::File::open(target.join("artifact")).unwrap();
    set_command_reader(&mut command, home);
    let busy = support::successful_report(&support::capture(&mut command));
    assert!(target.is_dir(), "{busy:?}");
    assert!(!removed_under_outer_pressure(&busy), "{busy:?}");

    drop(artifact);
    command
        .env_remove("PG_PROCESS_INVENTORY")
        .env_remove("PG_PROCESS_CWD_READER");
    let before =
        hygiene_cleanup_references(std::time::Instant::now() + Duration::from_secs(5)).unwrap();
    let evidence = serde_json::to_value(before).unwrap();
    let foreign = evidence["foreign_unreadable_processes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|pid| pid.as_str().unwrap())
        .collect::<Vec<_>>();
    if foreign.is_empty() {
        eprintln!("No unreadable foreign process was visible for the live fixture");
    }
    let idle = support::successful_report(&support::capture(&mut command));
    if !foreign.is_empty() {
        assert!(
            foreign
                .iter()
                .any(|pid| idle["unreadable_processes"][*pid].is_string()),
            "{idle:?}"
        );
    }
    assert!(!target.exists(), "{idle:?}");
    assert!(removed_under_outer_pressure(&idle), "{idle:?}");
}

/// Check that pressure reclamation was the stage which removed the target.
fn removed_under_outer_pressure(report: &serde_json::Value) -> bool {
    report["actions"].as_array().unwrap().iter().any(|action| {
        let action = action.as_str().unwrap();
        action.starts_with("removed ") && action.contains("reason=outer_drive_pressure")
    })
}

/// A configured sparse drive with no readable backing file produces an alarm and no preview.
#[test]
fn unreadable_outer_volume_fails_the_hygiene_preview() {
    let (fixture, repo, roots) = fixture();
    let home = fixture.path();
    drive_profile(
        home,
        &repo,
        r#"
[[drives]]
path = "/proc"
roles = ["cache"]
order = 1
alarm_free_gb = 7
cleanup_free_gb = 11
[drives.wsl]
vhdx = 'Q:\example\unavailable.vhdx'
task = 'example-task'
"#,
    );
    let inventory = serde_json::json!({
        "version": 1, "cwds": [], "open_paths": [], "cargo_targets": [],
        "own_processes_complete": true
    });
    let reader = pg_worker_core::executable_test_support::write_script(
        home,
        "reader",
        &format!("#!/bin/sh\nprintf '%s' '{inventory}'\n"),
    );
    let mut cmd = pressure_cli(home, &repo, &roots, &reader, "state", "--dry-run");
    // The Windows-path translator points at a missing fixture regardless of the test host.
    pg_worker_core::executable_test_support::write_script(
        home,
        "wslpath",
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > wslpath-invocation\nprintf '/nonexistent-plangraph-fixture.vhdx\\n'\n",
    );
    let path = std::iter::once(home.to_path_buf())
        .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))
        .collect::<Vec<_>>();
    cmd.env("PATH", std::env::join_paths(path).unwrap());
    let output = support::capture(&mut cmd);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(
        fs::read_to_string(home.join("wslpath-invocation")).unwrap(),
        "-u\nQ:\\example\\unavailable.vhdx\n"
    );
    let report = support::printed_report(&output);
    assert_eq!(report["alarm"], true, "{report:?}");
    assert!(
        report["error"]
            .as_str()
            .unwrap()
            .contains("outer free space unavailable"),
        "{report:?}"
    );
    assert!(!home.join("state/disk-hygiene-delete-preview.json").exists());
}
