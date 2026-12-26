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
        let db = Connection::open(directory.path().join("leg-state.sqlite")).unwrap();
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
            "INSERT INTO leg_events VALUES (NULL,?1,NULL,NULL,?2,?3,NULL,?4,?5,'review-probe',?6)",
            (
                MODEL,
                status,
                body,
                reset,
                pg_worker_core::run::finalize::now(),
                if status == 200 {
                    "provider-probe"
                } else {
                    "harness-stderr"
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
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph-spawn"))
            .args(["--state"])
            .arg(fixture)
            .args(["probe", "--leg", LEG, "--despite-limit", "--json"])
            .env("PG_SPAWND_ADAPTER", adapter)
            .env("FIXTURE", fixture)
            .env("PASS", if status == 200 { "true" } else { "false" })
            .output()
            .unwrap();
        std::fs::remove_file(fixture.join("fake.sqlite")).unwrap();
        output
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
    let repeated = fixture.probe(200, "", None);
    assert_eq!(repeated.status.code(), Some(2), "{repeated:?}");
    assert!(String::from_utf8_lossy(&repeated.stderr).contains("recovery probe cooldown"));
    assert_eq!(fixture.calls(), 1);
}

#[test]
fn recovery_refusal_preserves_the_reset_unless_the_provider_names_a_new_one() {
    for named in [false, true] {
        let fixture = Fixture::new();
        let new_reset = fixture.reset - 3_600.;
        let message = if named {
            "HTTP 429: quota resets in 1 hour"
        } else {
            "HTTP 429: quota"
        };
        let output = fixture.probe(429, message, Some(new_reset));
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
