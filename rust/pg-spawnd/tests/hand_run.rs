#![cfg(target_os = "linux")]

#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
#[path = "hand_run/priority.rs"]
mod priority;
mod spawn_attempt_delivery;
#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Fixture {
    root: tempfile::TempDir,
    checkout: PathBuf,
    target: PathBuf,
    bin: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let checkout = root.path().join("checkout");
        let target = root.path().join("cargo-target");
        let bin = root.path().join("bin");
        for dir in [&checkout, &target, &bin] {
            fs::create_dir(dir).unwrap();
        }
        fs::create_dir(checkout.join(".git")).unwrap();
        Self {
            root,
            checkout,
            target,
            bin,
        }
    }

    fn executable(&self, name: &str, body: &str) -> PathBuf {
        let path = self.bin.join(name);
        pg_worker_core::executable_test_support::write_private_executable(
            &path,
            format!("#!/bin/sh\n{body}\n"),
        );
        path
    }

    fn command(&self, target: Option<&Path>) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
        cmd.current_dir(&self.checkout)
            .env_clear()
            .env("HOME", self.root.path())
            .env("PATH", &self.bin)
            .env("PLANGRAPH_CARGO_TARGET_DIR", &self.target)
            .env("FIXTURE_MARKER", self.root.path().join("spawned"));
        if let Some(target) = target {
            cmd.env("CARGO_TARGET_DIR", target);
        }
        cmd.arg("hand-run");
        cmd
    }
}

#[test]
fn hand_started_writer_clone_reuses_its_leased_cargo_target() {
    let fixture = detached_fixture();
    let writer = fixture.executable(
        "codex",
        r#"
test "$CARGO_TARGET_DIR" = "$CARGO_BUILD_BUILD_DIR" || exit 2
test "$CARGO_TARGET_DIR" != "$PLANGRAPH_CARGO_TARGET_DIR" || exit 3
printf '%s' "$CARGO_TARGET_DIR" > "$HOME/target-path"
if [ "$1" = resume ]; then
    test -f "$CARGO_TARGET_DIR/warm"
else
    printf warm > "$CARGO_TARGET_DIR/warm"
fi"#,
    );
    let output = fixture
        .command(Some(&fixture.target))
        .env("PLANGRAPH_CARGO_TARGET_CAP_GB", "0")
        .arg("--")
        .arg(&writer)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let path = fixture.root.path().join("target-path");
    let first = fs::read_to_string(&path).unwrap();
    let target = Path::new(&first);
    assert_eq!(
        target.parent(),
        Some(fixture.target.with_file_name("cargo-target-pool").as_path())
    );
    assert!(!pg_worker_core::cargo_pool::lease_file_path(target)
        .unwrap()
        .exists());
    let output = fixture
        .command(Some(&fixture.target))
        .args(["--unit", "writer-fixture", "--result", "result", "--"])
        .arg(&writer)
        .arg("resume")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(path).unwrap(), first);
    assert!(fs::read_to_string(fixture.checkout.join("result"))
        .unwrap()
        .contains("rc=0"));
}

#[test]
fn foreground_writer_refuses_missing_empty_or_checkout_local_target_before_spawn() {
    let fixture = detached_fixture();
    let marker = fixture.root.path().join("spawned");
    let writer = fixture.executable(
        "codex",
        r#"printf '%s' "$CARGO_TARGET_DIR" > "$FIXTURE_MARKER""#,
    );
    let local = fixture.checkout.join("rust/target");
    for value in [None, Some(Path::new("")), Some(local.as_path())] {
        let output = fixture
            .command(value)
            .arg("--")
            .arg(&writer)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("CARGO_TARGET_DIR") || stderr.contains("explicit shared target"),
            "{stderr}"
        );
        assert!(!marker.exists(), "the writer must not start");
    }
    // The same writer starts once the shared target is named, and runs on a leased slot of its pool.
    let output = fixture
        .command(Some(&fixture.target))
        .env("PLANGRAPH_CARGO_TARGET_CAP_GB", "0")
        .arg("--")
        .arg(&writer)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let ran = fs::read_to_string(&marker).expect("the child wrote its spawn marker");
    assert_eq!(
        Path::new(&ran).parent(),
        Some(fixture.target.with_file_name("cargo-target-pool").as_path())
    );
}

#[test]
fn detached_writer_refuses_bad_targets_before_systemd_starts() {
    let fixture = detached_fixture();
    let writer = fixture.executable("codex", "exit 0");
    let local = fixture.checkout.join("rust/target");
    for value in [Some(Path::new("")), Some(local.as_path()), None] {
        let output = fixture
            .command(value)
            .args(["--unit", "writer-fixture", "--result", "result", "--"])
            .arg(&writer)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("CARGO_TARGET_DIR"));
        assert!(!fixture.root.path().join("spawned").exists());
    }
}

/// A hand clone gets the host's jobs and incremental mode from the one builder, never its own.
#[test]
fn hand_clone_gets_the_builders_jobs_and_incremental_mode() {
    let fixture = detached_fixture();
    let writer = fixture.executable(
        "codex",
        r#"printf '%s %s' "$CARGO_BUILD_JOBS" "$CARGO_INCREMENTAL" > "$HOME/settings""#,
    );
    let output = fixture
        .command(Some(&fixture.target))
        .env("PLANGRAPH_CARGO_TARGET_CAP_GB", "0")
        .env("CARGO_INCREMENTAL", "stale")
        .arg("--")
        .arg(&writer)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let settings = fs::read_to_string(fixture.root.path().join("settings")).unwrap();
    let (jobs, incremental) = settings.split_once(' ').unwrap();
    assert!(jobs.parse::<usize>().is_ok_and(|jobs| jobs >= 1));
    assert_eq!(
        incremental,
        pg_worker_core::rust_build::RustBuild::current().incremental_flag()
    );
}

/// `cargo test` of whole packages builds about 290 test programs: a hand clone is refused.
#[test]
fn hand_clone_is_refused_a_whole_package_test_build() {
    let fixture = detached_fixture();
    let cargo = fixture.executable("cargo", r#": > "$FIXTURE_MARKER""#);
    let output = fixture
        .command(Some(&fixture.target))
        .env("PLANGRAPH_CARGO_TARGET_CAP_GB", "0")
        .arg("--")
        .arg(&cargo)
        .args(["test", "-p", "pg-spawnd"])
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("whole packages"));
    assert!(!fixture.root.path().join("spawned").exists());
    let one = fixture
        .command(Some(&fixture.target))
        .env("PLANGRAPH_CARGO_TARGET_CAP_GB", "0")
        .arg("--")
        .arg(&cargo)
        .args(["test", "-p", "pg-spawnd", "--lib"])
        .output()
        .unwrap();
    assert!(one.status.success(), "{one:?}");
}

fn detached_fixture() -> Fixture {
    let fixture = Fixture::new();
    fixture.executable("git", "exit 0");
    fixture.executable("cargo", "exit 0");
    fixture.executable(
        "systemd-run",
        r#"
        : > "$FIXTURE_MARKER"
        export PATH=/manager/path
        while [ "$1" != -- ]; do
            [ "$#" -gt 0 ] || exit 2
            case "$1" in
                --setenv=*) export "${1#--setenv=}" ;;
            esac
            shift
        done
        shift
        # Type=exec acknowledges the executable start, independently of its exit status.
        "$@"
        exit 0
    "#,
    );
    fixture
}

#[test]
/// Foreground and detached writer declarations bind the registered ID and reviews clear it.
fn writer_provenance_hand_run_binds_registered_identity() {
    let fixture = detached_fixture();
    let state = fixture.root.path().join("spawner");
    let writer = fixture.executable(
        "codex",
        r#"printf '%s %s\n' "${PG_WRITER_MODEL-}" "${PG_WRITER_RUN_ID-}" > "$HOME/writer-identity"
test "${1-}" != fail"#,
    );
    let identity = fixture.root.path().join("writer-identity");
    let command = || {
        let mut command = fixture.command(Some(&fixture.target));
        command
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .env("PG_WRITER_MODEL", "inherited-model")
            .env("PG_WRITER_RUN_ID", "run-inherited");
        command
    };
    let result = fixture.root.path().join("result");
    let run = |flags: &[&str]| {
        let outcome = command()
            .args(flags)
            .arg("--")
            .arg(&writer)
            .output()
            .unwrap();
        assert!(outcome.status.success(), "{outcome:?}");
    };
    for flags in [
        vec!["--writer-model", "fixture-model"],
        vec![
            "--writer-model",
            "fixture-model",
            "--unit",
            "fixture-writer",
            "--result",
            result.to_str().unwrap(),
        ],
    ] {
        run(&flags);
        let row = fs::read_to_string(&identity).unwrap();
        let (model, id) = row.trim_end().split_once(' ').unwrap();
        assert_eq!(model, "fixture-model");
        let record: Value = serde_json::from_slice(
            &fs::read(state.join("runs").join(id).join("record.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(record["run_id"], id);
        assert_eq!(record["model"], model);
    }
    run(&["--review"]);
    assert_eq!(fs::read_to_string(&identity).unwrap(), " \n");
    let outcome = command()
        .args(["--writer-model", "fixture-model", "--"])
        .arg(&writer)
        .arg("fail")
        .output()
        .unwrap();
    assert!(!outcome.status.success(), "{outcome:?}");
    let row = fs::read_to_string(&identity).unwrap();
    let (model, id) = row.trim_end().split_once(' ').unwrap();
    let record: Value =
        serde_json::from_slice(&fs::read(state.join("runs").join(id).join("record.json")).unwrap())
            .unwrap();
    assert_eq!(record["run_id"], id);
    assert_eq!(record["model"], model);
    assert_eq!(record["status"], "failed");
    let refusal = command()
        .args(["--writer-model", "claude-Sonnet-4", "--"])
        .arg(&writer)
        .output()
        .unwrap();
    assert!(!refusal.status.success(), "{refusal:?}");
    assert_eq!(fs::read_to_string(identity).unwrap(), row);
}

#[test]
fn hand_writer_and_external_review_record_terminal_outcomes() {
    let fixture = detached_fixture();
    let state = fixture.root.path().join("spawner");
    let writer = fixture.executable("codex", "exit 0");
    let reviewer = fixture.executable("agy", "kill -TERM $$");
    let foreground_reviewer = fixture.executable("claude", "kill -TERM $$");
    let run = |target| {
        let mut command = fixture.command(target);
        command
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .env("PLANGRAPH_HOST", "workstation");
        command
    };
    assert!(run(Some(fixture.target.as_path()))
        .arg("--")
        .arg(writer)
        .status()
        .unwrap()
        .success());
    let review = fixture.root.path().join("review");
    assert_eq!(
        run(None)
            .args([
                "--unit-child",
                fixture.root.path().join("result").to_str().unwrap(),
                review.to_str().unwrap(),
                "--"
            ])
            .arg(reviewer)
            .status()
            .unwrap()
            .code(),
        Some(143)
    );
    assert_eq!(
        run(None)
            .args(["--review", "--"])
            .arg(foreground_reviewer)
            .status()
            .unwrap()
            .code(),
        Some(143)
    );
    let mut rows: Vec<Value> = fs::read_dir(state.join("runs"))
        .unwrap()
        .map(|entry| {
            serde_json::from_slice(&fs::read(entry.unwrap().path().join("record.json")).unwrap())
                .unwrap()
        })
        .collect();
    rows.sort_by_key(|v| v["harness"].as_str().unwrap().to_owned());
    assert_eq!(rows.len(), 3);
    for (row, role, harness, status) in [
        (&rows[0], "review", "agy", "cancelled"),
        (&rows[1], "review", "claude", "cancelled"),
        (&rows[2], "implement", "codex", "completed"),
    ] {
        assert_eq!(row["role"], role);
        assert_eq!(row["host"], "workstation");
        assert_eq!(row["harness"], harness);
        assert_eq!(row["status"], status);
        assert!(row["ended"].is_number());
    }
    spawn_attempt_delivery::check(
        &state,
        &[
            ("implement", "workstation", "codex", "ok"),
            ("review", "workstation", "agy", "cancelled"),
            ("review", "workstation", "claude", "cancelled"),
        ],
    );
}

#[test]
fn missing_codex_is_refused_before_systemd_starts() {
    let fixture = detached_fixture();
    let output = fixture
        .command(Some(&fixture.target))
        .args(["--unit", "writer-fixture", "--result"])
        .arg(fixture.root.path().join("result"))
        .args(["--", "codex", "exec"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("codex"));
    assert!(!fixture.root.path().join("spawned").exists());
}

#[test]
fn lifecycle_failure_preserves_harness_exit_status() {
    let fixture = Fixture::new();
    let state = fixture.root.path().join("spawner");
    for code in [42, 0] {
        let state = state.join(code.to_string());
        let reviewer = fixture.executable(
            "claude",
            &format!(
                "printf corrupt > \"$PLANGRAPH_SPAWN_STATE/run-lifecycle/published\"\nexit {code}"
            ),
        );
        let output = fixture
            .command(None)
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .args(["--review", "--"])
            .arg(reviewer)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("invalid lifecycle publication watermark"),
            "{stderr}"
        );
        assert_eq!(output.status.code(), Some(code), "{stderr}");
    }
}

#[test]
fn watchdog_skips_external_registrations() {
    let state = tempfile::tempdir().unwrap();
    let output = test_python::command()
        .args([
            "-c",
            r#"
import sys
from types import SimpleNamespace
from plangraph.spawner.stall_probe import probe_run

state = sys.argv[1]
run = dict(run_id='run-fixture', status='running', started=1)
assert probe_run(state, run, 2000)['rule'] == 'unknown'
hung = SimpleNamespace(enabled=True, probe=lambda *args, **kwargs: {'rule': 'unknown'})
for kind in ('fleet-session', 'external-harness'):
    for mode in (None, hung):
        assert probe_run(state, dict(run, run_kind=kind), 2000, hung=mode) is None, kind
"#,
        ])
        .arg(state.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn detached_child_preserves_exit_127_and_reports_empty_review() {
    let fixture = detached_fixture();
    let result = fixture.root.path().join("result");
    fixture.executable("codex", "git && cargo && exit 127");
    let output = fixture
        .command(Some(&fixture.target))
        .args(["--unit", "writer-fixture", "--result"])
        .arg(&result)
        .args(["--", "codex", "exec"])
        .output()
        .unwrap();
    let row = fs::read_to_string(&result).unwrap();
    assert!(row.lines().last().unwrap().contains("rc=127"), "{row}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("ALERT stuck-work"));

    fixture.executable("codex", "exit 0");
    let review = fixture.root.path().join("review");
    let result = fixture.root.path().join("review-result");
    fs::write(&review, "").unwrap();
    let output = fixture
        .command(None)
        .args(["--unit", "review-fixture", "--result"])
        .arg(&result)
        .arg("--review-output")
        .arg(&review)
        .args(["--", "codex", "exec"])
        .output()
        .unwrap();
    let row = fs::read_to_string(&result).unwrap();
    assert!(
        row.lines()
            .last()
            .unwrap()
            .contains("rc=0 verdict=no_verdict"),
        "{row}"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("ALERT stuck-work"));
}
