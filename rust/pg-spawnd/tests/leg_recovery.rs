//! Installed override command with a fake probe adapter and an isolated state store.
#![cfg(unix)]

use pg_worker_core::executable_test_support::write_executable;
use rusqlite::Connection;
use serde_json::Value;
use std::process::{Command, Output};

const LEG: &str = "fixture-review";
const MODEL: &str = "fixture/model";
const SCHEMA: &str = "CREATE TABLE leg_events (
    id INTEGER PRIMARY KEY, leg_key TEXT, account TEXT, combo TEXT, status INTEGER,
    body_excerpt TEXT, retry_after_s REAL, reset_at REAL, ts REAL, caller TEXT, source TEXT
)";

struct Fixture {
    directory: tempfile::TempDir,
    db: Connection,
    reset: f64,
}

impl Fixture {
    /// Seed a provider booking that is still active on this computer.
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let routing = directory.path().join("routing/plangraph");
        std::fs::create_dir_all(&routing).unwrap();
        let db = Connection::open(routing.join("leg-state.sqlite")).unwrap();
        db.execute(SCHEMA, []).unwrap();
        let now = pg_worker_core::run::finalize::now();
        let reset = now + 7_200.;
        db.execute(
            "INSERT INTO leg_events VALUES (NULL,?1,NULL,NULL,429,'old limit',NULL,?2,?3,'fixture','provider-response')",
            (MODEL, reset, now - 60.),
        ).unwrap();
        Self {
            directory,
            db,
            reset,
        }
    }

    /// Point the real installed CLI at a fake adapter that writes a single probe's observation.
    fn probe(&self, status: i64, body: &str, reset: Option<f64>) -> Output {
        let fixture = self.directory.path();
        let adapter = fixture.join("fake-probe");
        let fake = Connection::open(fixture.join("fake.sqlite")).unwrap();
        fake.execute_batch(SCHEMA).unwrap();
        fake.execute(
            "INSERT INTO leg_events VALUES (NULL,?1,NULL,NULL,?2,?3,NULL,?4,?5,'leg-probe',?6)",
            (
                MODEL,
                status,
                body,
                reset,
                pg_worker_core::run::finalize::now(),
                match status {
                    200 => "provider-probe",
                    503 => "liveness-probe",
                    _ => "harness-stderr",
                },
            ),
        )
        .unwrap();
        fake.close().unwrap();
        write_executable(&adapter, concat!(
            "#!/bin/sh\nset -eu\n",
            "printf 'call\\n' >> \"$FIXTURE/calls\"\n",
            "case \"$*\" in *--despite-limit*) exit 2;; esac\n",
            "mkdir -p \"$XDG_STATE_HOME/plangraph\"\n",
            "store=$XDG_STATE_HOME/plangraph/leg-state.sqlite\n",
            "cp \"$FIXTURE/fake.sqlite\" \"$store\"\n",
            "printf '{\"ok\":%s,\"probes\":[{\"id\":\"fixture-review\",\"ok\":%s}]}\\n' \"$PASS\" \"$PASS\"\n",
            "test \"$PASS\" = true\n",
        ));
        let output = self
            .command(&adapter)
            .env("FIXTURE", fixture)
            .env("PASS", if status == 200 { "true" } else { "false" })
            .output()
            .unwrap();
        std::fs::remove_file(fixture.join("fake.sqlite")).unwrap();
        output
    }

    /// Give the installed command distinct spawner and routing state roots.
    fn command(&self, adapter: &std::path::Path) -> Command {
        let root = self.directory.path();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_plangraph-spawn"));
        cmd.arg("--state")
            .arg(root)
            .args(["probe", "--leg", LEG, "--despite-limit", "--json"])
            .env("XDG_STATE_HOME", root.join("routing"))
            .env("PLANGRAPH_SPAWN_STATE", root.join("spawn-env"))
            .env("PG_SPAWND_ADAPTER", adapter);
        cmd
    }

    /// Return the still-active booking and the number of fake provider calls.
    fn remaining(&self) -> Option<f64> {
        self.db.query_row(
            "SELECT max(reset_at) FROM leg_events WHERE status = 429 AND source IN ('provider-response','harness-stderr')",
            [], |row| row.get(0),
        ).unwrap()
    }

    fn calls(&self) -> usize {
        std::fs::read_to_string(self.directory.path().join("calls"))
            .unwrap()
            .lines()
            .count()
    }
}

#[test]
fn recovery_success_clears_the_mark_and_a_repeat_cannot_call_the_adapter() {
    let fixture = Fixture::new();
    let output = fixture.probe(200, "", None);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["ok"],
        true
    );
    assert_eq!(fixture.remaining(), None);
    assert!(!fixture.directory.path().join("leg-state.sqlite").exists());
    let caller: String = fixture
        .db
        .query_row(
            "SELECT caller FROM leg_events WHERE status = 200",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(caller, "leg-probe");
    let repeated = fixture.probe(200, "", None);
    assert_eq!(repeated.status.code(), Some(2), "{repeated:?}");
    assert!(String::from_utf8_lossy(&repeated.stderr).contains("recovery probe cooldown"));
    assert_eq!(fixture.calls(), 1);
}

/// A local refusal has no provider call to count toward the cooldown.
#[test]
fn recovery_local_refusals_do_not_consume_the_cooldown() {
    for (reply, code) in [
        (r#"{"status":"refused","refusal":"ParameterRefused"}"#, 2),
        (r#"{"ok":true,"probes":[]}"#, 0),
        (
            r#"{"ok":false,"probes":[{"id":"fixture-review","ok":false,"state":"host-not-ready","infra":true}]}"#,
            3,
        ),
    ] {
        let fixture = Fixture::new();
        let adapter = fixture.directory.path().join("local-refusal");
        write_executable(
            &adapter,
            format!("#!/bin/sh\nprintf '%s\\n' '{reply}'\nexit {code}\n"),
        );
        assert!(!fixture.command(&adapter).output().unwrap().status.success());
        let output = fixture.probe(200, "", None);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(fixture.calls(), 1);
    }
    let fixture = Fixture::new();
    assert!(!fixture
        .command(&fixture.directory.path().join("missing-adapter"))
        .output()
        .unwrap()
        .status
        .success());
    let output = fixture.probe(200, "", None);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fixture.calls(), 1);
}

/// An ordinary writer liveness failure keeps its caller and cannot pose as a scheduled review.
#[test]
fn recovery_preserves_the_writer_probe_caller_on_failure() {
    let fixture = Fixture::new();
    fixture.db.execute("DELETE FROM leg_events", []).unwrap();
    let output = fixture.probe(503, "no commit", None);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let evidence: (String, String) = fixture
        .db
        .query_row(
            "SELECT caller,source FROM leg_events WHERE status=503",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(evidence, ("leg-probe".into(), "liveness-probe".into()));
}

/// The adapter supplies its configured timeout unless the user supplies one explicitly.
#[test]
fn recovery_uses_the_normal_probe_timeout_default() {
    let fixture = Fixture::new();
    let adapter = fixture.directory.path().join("record-probe-timeout");
    write_executable(&adapter, "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$ARGS\"\nprintf '%s\\n' '{\"ok\":true,\"probes\":[]}'\n");
    let path = fixture.directory.path().join("adapter-args");
    for explicit in [false, true] {
        let mut cmd = fixture.command(&adapter);
        cmd.env("ARGS", &path)
            .env("PLANGRAPH_LEG_PROBE_TIMEOUT_S", "41");
        if explicit {
            cmd.args(["--timeout", "17"]);
        }
        let _ = cmd.output().unwrap();
        let args = std::fs::read_to_string(&path).unwrap();
        assert_eq!(args.contains("--timeout\n17\n"), explicit, "{args}");
        assert_eq!(args.contains("--timeout\n"), explicit, "{args}");
    }
}

/// The outer adapter deadline honors the same environment value even when the adapter hangs.
#[test]
fn recovery_stops_a_hung_adapter_at_the_configured_deadline() {
    let fixture = Fixture::new();
    let adapter = fixture.directory.path().join("hung-probe");
    write_executable(&adapter, "#!/bin/sh\nexec /bin/sleep 45\n");
    let output = fixture
        .command(&adapter)
        .env("PLANGRAPH_LEG_PROBE_TIMEOUT_S", "0.1")
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(error.contains("adapter timed out"), "{error}");
}

#[test]
fn recovery_refusal_preserves_the_reset_unless_the_provider_names_a_new_one() {
    let later = chrono::Local::now() + chrono::Duration::hours(1);
    for (message, named) in [
        ("HTTP 429: quota".into(), false),
        ("HTTP 429: quota resets in 1 hour".into(), true),
        (
            format!(
                "You've hit your usage limit. Try again at {}.",
                later.format("%I:%M %p")
            ),
            true,
        ),
    ] {
        let fixture = Fixture::new();
        let new_reset = fixture.reset - 3_600.;
        let output = fixture.probe(429, &message, Some(new_reset));
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(
            fixture.remaining(),
            Some(if named { new_reset } else { fixture.reset })
        );
        assert_eq!(fixture.calls(), 1);
    }
}

/// The installed review route reports the age of local unscoped probe evidence.
#[test]
fn review_route_reports_probe_age_without_changing_admission() {
    let fixture = Fixture::new();
    let root = fixture.directory.path();
    let now = pg_worker_core::run::finalize::now().floor();
    let stamp = now - 30. * 24. * 60. * 60.;
    for (at, account) in [
        (stamp, None),
        (now - 2., Some("fixture-account")),
        (now + 60., None),
    ] {
        fixture.db.execute(
            "INSERT INTO leg_events (leg_key,account,status,ts,source) VALUES (?1,?2,503,?3,'review-liveness-probe')",
            (MODEL, account, at),
        ).unwrap();
    }
    let adapter = root.join("route-adapter");
    write_executable(&adapter, concat!(
        "#!/bin/sh\n",
        "printf '%s\\n' '{\"legs\":[{\"id\":\"fixture-review\",\"model\":\"fixture/model\",\"harness\":\"opencode\"}],\"candidates\":[{\"leg\":\"fixture-review\"}],\"skipped\":[]}'\n",
    ));
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph-spawn"))
        .arg("--state")
        .arg(root)
        .args(["route", "--role", "review", "--json"])
        .env("PG_SPAWND_ADAPTER", adapter)
        .env("XDG_STATE_HOME", root.join("routing"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    let candidate = &plan["candidates"][0];
    assert_eq!(candidate["last_probe_at"], stamp);
    assert!(candidate["probe_age_seconds"].as_f64().unwrap() >= now - stamp);
    assert_eq!(plan["legs"][0]["id"], LEG);
    assert_eq!(fixture.remaining(), Some(fixture.reset));
}
