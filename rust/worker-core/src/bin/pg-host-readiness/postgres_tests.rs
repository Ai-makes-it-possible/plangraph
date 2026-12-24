// Drive the readiness command and its published record with controlled PostgreSQL tools.
use pg_worker_core::{
    executable_test_support::write_private_executable,
    host_readiness::Record,
    run::record_io,
    test_postgres::{Managed, Status, POSTGRES_ENV},
};
use serde_json::Value;
use std::{
    env, fs,
    os::unix::fs::{symlink, PermissionsExt},
    process::Command,
};

struct Probe {
    home: tempfile::TempDir,
    fixture: Managed,
    state: std::path::PathBuf,
    host: String,
}

impl Probe {
    /// Install fake tools and prepare private directories without a database assignment.
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let path = home.path();
        let root = path.join(".local/state/plangraph/writer-test-postgres");
        let fixture = Managed {
            data: root.join("data"),
            socket: root.join("socket"),
            root,
            assignment: path.join(".config/plangraph/writer-test-postgres.env"),
            tools: path.join("tools"),
        };
        for dir in [
            &fixture.data,
            &fixture.socket,
            fixture.assignment.parent().unwrap(),
            &fixture.tools,
        ] {
            record_io::ensure_private_dir(dir).unwrap();
        }
        for (name, script) in [
            ("initdb", "test -e \"$HOME/version16\" && echo 'initdb (PostgreSQL) 16.4' || echo 'initdb (PostgreSQL) 15.4'"),
            ("postgres", "exit 0"), ("pg_isready", "exit 0"), ("createdb", "exit 0"),
            ("psql", r#"test "$1" = -h && test "$2" = "$HOME/.local/state/plangraph/writer-test-postgres/socket" || exit 2
case "$*" in *'inet_server_addr() IS NULL'*) ;; *) exit 3 ;; esac
test -e "$HOME/connected" && echo "$HOME/.local/state/plangraph/writer-test-postgres/data""#),
            ("python3", "test -e \"$HOME/client\""),
        ] {
            write_private_executable(fixture.tools.join(name), format!("#!/bin/sh\n{script}\n"));
        }
        let registry = path.join("hosts.json");
        let json = include_str!("../../../../../docs/schemas/examples/hosts.example.json");
        fs::write(&registry, json).unwrap();
        let host = pg_worker_core::hosts::HostRegistry::load(&registry)
            .unwrap()
            .self_host()
            .id
            .clone();
        let state = path.join("state");
        Self {
            home,
            fixture,
            state,
            host,
        }
    }

    /// Run the ordinary readiness entry point with both output formats.
    fn report(&self, expected: &str) {
        let path = self.home.path();
        let run = |json| {
            Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tests::postgres::postgres_fixture_reports_presence_without_global_failure",
                    "--nocapture",
                ])
                .env_clear()
                .env("HOME", path)
                .env("PATH", &self.fixture.tools)
                .env("PG_BIN", &self.fixture.tools)
                .env(
                    "PLANGRAPH_TEST_READINESS_FORMAT",
                    if json { "json" } else { "text" },
                )
                .current_dir(path)
                .output()
                .unwrap()
        };
        let json = run(true);
        assert!(json.status.success(), "{:?}", json.stderr);
        let json_stdout = String::from_utf8_lossy(&json.stdout);
        let (_, data) = json_stdout.split_once("fixture-readiness-start\n").unwrap();
        let value: Value = serde_json::from_str(data.lines().next().unwrap()).unwrap();
        assert_eq!(value["postgres_test_fixture"], expected);
        let text = run(false);
        assert!(text.status.success(), "{:?}", text.stderr);
        assert!(String::from_utf8_lossy(&text.stdout)
            .lines()
            .any(|line| line == format!("postgres_test_fixture {expected}")));
        let record = Record::read(&self.state, &self.host, "workspace-write").unwrap();
        assert_eq!(record.postgres_test_fixture.unwrap().label(), expected);
        assert!([json.stdout, json.stderr, text.stdout, text.stderr]
            .iter()
            .all(|bytes| !String::from_utf8_lossy(bytes).contains(&self.fixture.dsn())));
    }

    /// Create a flag recognized by a fixture executable.
    fn enable(&self, name: &str) {
        fs::write(self.home.path().join(name), "").unwrap();
    }
}

/// Observe each prerequisite through the binary and the published host record.
#[test]
fn postgres_fixture_reports_presence_without_global_failure() {
    if let Ok(format) = env::var("PLANGRAPH_TEST_READINESS_FORMAT") {
        let mut args = vec![
            "--registry".into(),
            "hosts.json".into(),
            "--state".into(),
            "state".into(),
        ];
        if format == "json" {
            args.push("--json".into());
        }
        let mut output = Vec::new();
        crate::run(args.into_iter(), &mut output).unwrap();
        println!(
            "\nfixture-readiness-start\n{}",
            String::from_utf8(output).unwrap()
        );
        return;
    }
    assert_fixture_status_does_not_block_general_readiness();
    let probe = Probe::new();
    probe.report("missing_tools");
    probe.enable("version16");
    probe.report("missing_assignment");
    let assignment = &probe.fixture.assignment;
    record_io::atomic_write_private(
        assignment,
        format!("{}={}\n", POSTGRES_ENV[0], probe.fixture.dsn()).as_bytes(),
    )
    .unwrap();
    fs::set_permissions(assignment, fs::Permissions::from_mode(0o644)).unwrap();
    probe.report("unsafe_assignment");
    fs::set_permissions(assignment, fs::Permissions::from_mode(0o600)).unwrap();
    probe.report("client_unavailable");
    // A non-executable checkout Python leaves the system fallback available.
    let local = probe.home.path().join(".venv/bin/python");
    fs::create_dir_all(local.parent().unwrap()).unwrap();
    fs::write(&local, "").unwrap();
    fs::set_permissions(local, fs::Permissions::from_mode(0o600)).unwrap();
    probe.enable("client");
    probe.report("connection_failed");
    let socket = &probe.fixture.socket;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o666)).unwrap();
    probe.report("unsafe_assignment");
    fs::remove_dir(socket).unwrap();
    record_io::create_private_dir(socket).unwrap();
    probe.enable("connected");
    probe.report("present");
    let link = assignment.with_extension("copy");
    fs::rename(assignment, &link).unwrap();
    symlink(link, assignment).unwrap();
    probe.report("unsafe_assignment");

    let legacy: Record = serde_json::from_value(serde_json::json!({
        "host":"fixture","sandbox":"workspace-write","checked_at":100,"errors":[],"sandbox_ok":true
    }))
    .unwrap();
    assert_eq!(legacy.postgres_test_fixture, None);
    assert_eq!(legacy.refusal("fixture", "workspace-write", 100), None);
}

/// Fixture status is independent of general readiness on a healthy host.
fn assert_fixture_status_does_not_block_general_readiness() {
    let mut report = crate::Report {
        sandbox_status: crate::host_readiness::SandboxStatus::from_probe(Ok(())),
        ..Default::default()
    };
    for status in [
        Status::MissingTools,
        Status::MissingAssignment,
        Status::UnsafeAssignment,
        Status::ClientUnavailable,
        Status::ConnectionFailed,
        Status::Present,
    ] {
        report.postgres_test_fixture = Some(status);
        assert!(crate::readiness_ok(&report), "{status:?}");
        let json = crate::json_report(&report).unwrap();
        assert_eq!(json["ok"], true);
        assert_eq!(json["postgres_test_fixture"], status.label());
    }
}
