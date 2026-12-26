//! Exercise the actual setup CLI with a staged release and an isolated user systemd double.
#![cfg(target_os = "linux")]
use pg_worker_core::{
    executable_test_support::write_executable,
    fleet_series::{self, Sample},
};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    process::Command,
};

/// Setup installs and enables the manifest timer, and names the host with stale or missing evidence.
#[test]
fn setup_fleet_series_installs_and_checks_every_worker() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let state = home.join("fixture-state");
    let config = home.join(".config/plangraph");
    let systemd = home.join(".config/systemd/user");
    let release = root.path().join("release");
    let bin = root.path().join("test-bin");
    for dir in [&config, &release, &bin] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(
        config.join("plangraph.env"),
        format!("PLANGRAPH_SPAWN_STATE={}\n", state.display()),
    )
    .unwrap();
    let cli = release.join("plangraph");
    write_executable(&cli, fs::read(env!("CARGO_BIN_EXE_plangraph")).unwrap());
    write_executable(release.join("pg-fleet-series"), "#!/bin/sh\nexit 0\n");
    write_executable(
        bin.join("systemctl"),
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$CALLS"
[ "$1" = --user ] || exit 9
case "$2" in
    daemon-reload|enable|start) exit 0 ;;
    is-enabled|is-active) [ -f "$HOME/.config/systemd/user/pg-fleet-series.timer" ]; exit $? ;;
    *) exit 9 ;;
esac
"#,
    );
    let host = |id, transport| {
        json!({
            "id":id,"aliases":[],"os":"linux","transport":transport,"roles":["implement"],
            "state_dir":state,"env":{"PG_HOST_ROLES":"worker"},
            "warmup":{"warmup_s":1,"ramp_mb":{"implement":4096}},"session_mb":4096,
            "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
            "repos":{}
        })
    };
    let mut local = host("fern", "local");
    local.as_object_mut().unwrap().remove("env");
    fs::write(
        config.join("hosts.json"),
        json!({"version":1,"self":"fern","hosts":[local,host("heather","ssh")]}).to_string(),
    )
    .unwrap();
    let setup = |mode| {
        Command::new(&cli)
            .env_clear()
            .env("HOME", &home)
            .env("PATH", &bin)
            .env("CALLS", root.path().join("systemctl-calls"))
            .args(["setup", mode, "--component", "pg-fleet-series"])
            .output()
            .unwrap()
    };
    let applied = setup("apply");
    assert!(applied.status.success(), "{applied:?}");
    let program = home.join(".local/bin/pg-fleet-series");
    assert_eq!(
        fs::read(&program).unwrap(),
        fs::read(release.join("pg-fleet-series")).unwrap()
    );
    assert_ne!(
        fs::metadata(&program).unwrap().permissions().mode() & 0o100,
        0
    );
    assert!(fs::read_to_string(systemd.join("pg-fleet-series.service"))
        .unwrap()
        .contains("ExecStart=%h/.local/bin/pg-fleet-series sample"));
    assert!(fs::read_to_string(root.path().join("systemctl-calls"))
        .unwrap()
        .contains("--user enable --now pg-fleet-series.timer"));

    // A repeat apply of the same release rewrites neither the executable nor the unit files.
    let stamps = || {
        let mut files: Vec<_> = fs::read_dir(&systemd)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .chain([program.clone()])
            .map(|path| {
                let meta = fs::metadata(&path).unwrap();
                (path, meta.ino(), meta.ctime(), meta.ctime_nsec())
            })
            .collect();
        files.sort();
        files
    };
    let installed = stamps();
    let repeated = setup("apply");
    assert!(repeated.status.success(), "{repeated:?}");
    assert_eq!(stamps(), installed);
    assert!(String::from_utf8(repeated.stdout)
        .unwrap()
        .contains("fern pg-fleet-series .local/bin/pg-fleet-series ok"));

    let timer = systemd.join("pg-fleet-series.timer");
    let saved_timer = fs::read(&timer).unwrap();
    fs::remove_file(&timer).unwrap();
    let missing = setup("check");
    assert!(!missing.status.success(), "{missing:?}");
    let lines = String::from_utf8(missing.stdout).unwrap();
    assert!(
        lines.lines().any(|line| line.contains("fern")
            && line.contains("pg-fleet-series.timer")
            && line.ends_with("drift")),
        "{lines}"
    );
    for host in ["fern", "heather"] {
        assert!(
            lines.contains(&format!("pg-fleet-series {host} reading missing")),
            "{lines}"
        );
    }
    fs::write(timer, saved_timer).unwrap();

    let clock = pg_worker_core::fleet_collect::now();
    let history = |host: &str, ts| {
        fleet_series::append(
            &state.join("fleet"),
            &mut Sample {
                host: host.into(),
                ts,
                reachable: true,
                cores: 8,
                cpu_load: Some(1.0),
                mem_avail_mb: Some(16000),
                ..Sample::default()
            },
        )
        .unwrap()
    };
    history("fern", clock);
    history("heather", clock - 121);
    let stale = setup("check");
    assert!(!stale.status.success(), "{stale:?}");
    let lines = String::from_utf8(stale.stdout).unwrap();
    assert!(
        lines
            .lines()
            .any(|line| line.contains("heather") && line.contains("old")),
        "{lines}"
    );
    fleet_series::append(
        &state.join("fleet"),
        &mut Sample {
            host: "heather".into(),
            ts: clock,
            ..Sample::default()
        },
    )
    .unwrap();
    let unreachable = setup("check");
    assert!(!unreachable.status.success(), "{unreachable:?}");
    assert!(String::from_utf8(unreachable.stdout)
        .unwrap()
        .contains("heather reading host unreachable"));
    history("heather", clock);
    let healthy = setup("check");
    assert!(healthy.status.success(), "{healthy:?}");
}
