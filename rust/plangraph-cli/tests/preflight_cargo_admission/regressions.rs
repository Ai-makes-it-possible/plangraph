use super::{script, Fixture};
use pg_worker_core::cargo_cache;
use serde_json::{json, Value};
use std::{fs, path::Path, process, thread, time::Duration};

#[test]
fn unavailable_policy_key_still_runs_independent_policy_checks() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    fs::write(root.join("rust/pg-policy"), "not a source directory").unwrap();
    fs::write(
        root.join("tools/checks/check_changelog_docs.py"),
        "print('independent policy check ran')\n",
    )
    .unwrap();
    let (status, _, lookup) = fixture
        .native(
            &["data", "policy-target"],
            |_| json!({"root": root, "target": fixture.target()}),
        )
        .finish();
    assert!(status.success(), "{lookup}");
    assert_eq!(lookup.lines().next().unwrap(), "null");
    let run = fixture.start("bad-key", "", &fixture.head);
    let terminal = run.row("terminal", "admission_failed");
    assert!(terminal["pid"].is_null(), "{terminal}");
    let (status, extra, detail) = run.finish();
    assert_eq!(status.code(), Some(1), "{detail}");
    assert!(extra.is_empty(), "{detail}");
    assert!(
        detail.contains("pg-policy build: pg-policy cache key unavailable"),
        "{detail}"
    );
    assert!(detail.contains("independent policy check ran"), "{detail}");
    assert!(!root.join("bad-key.children").exists());
}

#[test]
fn compiler_deadline_includes_lease_wait_and_reaps_the_child() {
    let fixture = Fixture::new();
    let target = fixture.target();
    let lease = cargo_cache::try_exclusive_lease(&target).unwrap().unwrap();
    let root = fixture.dir.path();
    let expired = fixture.native(&["preflight-process", "cargo", "clippy"], |env| {
        json!([root, env, 0.3, process::id()])
    });
    let wait = expired.row("wait", "target_busy");
    let terminal = expired.row("terminal", "child_failed");
    assert_eq!(terminal["request_id"], wait["request_id"]);
    assert!(terminal["pid"].is_null());
    let (status, extra, detail) = expired.finish();
    assert_eq!(status.code(), Some(1), "{detail}");
    assert!(extra.is_empty(), "{detail}");
    assert!(
        detail.contains("Cargo deadline expired before spawn"),
        "{detail}"
    );
    assert!(!root.join("native.children").exists());
    drop(lease);

    let active = fixture.native(&["preflight-process", "cargo", "clippy"], |env| {
        json!([root, env, 0.5, process::id()])
    });
    let spawned = active.row("active", "spawned");
    assert!(cargo_cache::try_exclusive_lease(&target).unwrap().is_none());
    let worker_file = root.join("native.grandchild");
    wait_for_file(&worker_file);
    let worker = fs::read_to_string(worker_file).unwrap();
    let end = active.row("terminal", "child_failed");
    assert_eq!(end["request_id"], spawned["request_id"]);
    assert_eq!(end["pid"], spawned["pid"]);
    let (status, extra, detail) = active.finish();
    assert_eq!(status.code(), Some(1), "{detail}");
    assert!(extra.is_empty(), "{detail}");
    assert!(
        detail.contains("Cargo preflight deadline exceeded"),
        "{detail}"
    );
    assert!(!Path::new("/proc")
        .join(end["pid"].as_u64().unwrap().to_string())
        .exists());
    assert!(
        !process_can_run(worker.trim()),
        "compiler descendant {worker}"
    );
    assert!(cargo_cache::try_exclusive_lease(&target).unwrap().is_some());
}

fn process_can_run(pid: &str) -> bool {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat"));
    stat.ok()
        .and_then(|stat| pg_worker_core::run::group_unix::parse_stat(&stat))
        .is_some_and(|(state, _, _)| !matches!(state, 'Z' | 'X'))
}

#[test]
fn losing_the_caller_cancels_the_compiler_before_releasing_the_lease() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    let mut caller = process::Command::new("sleep").arg("30").spawn().unwrap();
    let run = fixture.native(&["preflight-process", "cargo", "clippy"], |env| {
        json!([root, env, 10, caller.id()])
    });
    let start = run.row("active", "spawned");
    caller.kill().unwrap();
    caller.wait().unwrap();
    let end = run.row("terminal", "cancelled");
    assert_eq!(end["request_id"], start["request_id"]);
    assert_eq!(end["pid"], start["pid"]);
    assert!(end["child_exit_ns"].is_u64());
    let (status, extra, detail) = run.finish();
    assert_eq!(status.code(), Some(1), "{detail}");
    assert!(extra.is_empty(), "{detail}");
    assert!(cargo_cache::try_exclusive_lease(&fixture.target())
        .unwrap()
        .is_some());
}

#[test]
fn stale_policy_discards_early_artifact_even_when_the_ref_returns() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    fixture.point("moving", &fixture.head);
    let run = fixture.start("stale-artifact", "artifact-first", "moving");
    let spawned = run.row("active", "spawned");
    wait_for_file(&root.join("stale-artifact.artifact"));
    fixture.point("moving", &fixture.base);
    wait_for_file(&root.join("stale-artifact.terminated"));
    fixture.point("moving", &fixture.head);
    let end = run.row("terminal", "stale_head");
    assert_eq!(end["request_id"], spawned["request_id"]);
    assert_eq!(end["pid"], spawned["pid"]);
    let (status, _, detail) = run.finish();
    assert_eq!(status.code(), Some(1), "{detail}");
    assert!(detail.contains("FAIL policy"), "{detail}");
    assert!(!detail.contains("compiler-artifact"), "{detail}");
}

pub(super) fn wait_for_file(path: &Path) {
    for _ in 0..300 {
        if path.is_file() {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("missing marker: {}", path.display());
}

#[test]
fn malformed_disk_settings_refuse_before_compiler_spawn() {
    let fixture = Fixture::new();
    fs::write(
        fixture.dir.path().join("bad.json"),
        r#"{"worktree_root": ["/"]}"#,
    )
    .unwrap();
    let run = fixture.start_configured("malformed", "", &fixture.head, true, |cmd| {
        cmd.env("PLANGRAPH_SETTINGS", "bad.json");
    });
    let end = run.row("terminal", "admission_failed");
    assert!(end["pid"].is_null(), "{end}");
    let (status, _, detail) = run.finish();
    assert_eq!(status.code(), Some(1), "{detail}");
    assert!(
        detail.contains("disk_low: runtime measurement or configuration unavailable"),
        "{detail}"
    );
}

#[test]
fn standalone_policy_build_leases_and_returns_its_own_copy() {
    let fixture = Fixture::new();
    let target = fixture.target();
    for leaf in ["first", "target/second"] {
        let root = fixture.dir.path().join(leaf);
        let source = root.join("rust/pg-policy/src");
        fs::create_dir_all(&source).unwrap();
        fs::write(root.join("rust/Cargo.toml"), "[workspace]\n").unwrap();
        fs::write(source.join("main.rs"), leaf).unwrap();
    }
    let mut cache_paths = Vec::new();
    let mut copies = Vec::new();
    for (name, relative) in [("first-build", "first"), ("second-build", "target/second")] {
        let root = fixture.dir.path().join(relative);
        let stage = tempfile::tempdir().unwrap();
        let run = fixture.native(&["data", "preflight-policy"], |mut env| {
            env["FIXTURE_BLOCK"] = json!("build");
            env["FIXTURE_REQUEST"] = json!(name);
            json!([root, env, stage.path().join("artifact"), process::id()])
        });
        wait_for_file(&fixture.dir.path().join(format!("{name}.children")));
        assert!(cargo_cache::try_exclusive_lease(&target).unwrap().is_none());
        fixture.release(name);
        let (status, receipts, detail) = run.finish();
        assert!(status.success(), "{detail}");
        assert!(
            receipts.is_empty(),
            "a manifest-only build has no Git comparison: {detail}"
        );
        let result: Value = serde_json::from_str(detail.lines().next().unwrap()).unwrap();
        assert_eq!(result[0], 0, "{detail}");
        let copy = Path::new(result[2].as_str().unwrap());
        assert!(copy.starts_with(stage.path()));
        let cached = fixture
            .native(
                &["data", "policy-target"],
                |_| json!({"root": root, "target": target}),
            )
            .finish()
            .2;
        let cache = Path::new(serde_json::from_str::<String>(&cached).unwrap().as_str())
            .join("debug/pg-policy");
        cache_paths.push(cache.clone());
        fs::write(cache, "corrupted shared copy").unwrap();
        copies.push((stage, copy.to_owned(), name));
    }
    assert_ne!(cache_paths[0], cache_paths[1]);
    for (_stage, path, name) in copies {
        assert!(fs::read_to_string(path).unwrap().contains(name));
    }
}

#[test]
fn help_needs_no_cleanup_cli_and_default_root_follows_the_entry_script() {
    let fixture = Fixture::new();
    let script_path = fixture.dir.path().join("tools/preflight.py");
    let help = super::test_python::command()
        .arg(&script_path)
        .arg("--help")
        .env("PLANGRAPH_CI_BIN", fixture.dir.path().join("missing-cli"))
        .output()
        .unwrap();
    assert!(help.status.success(), "{help:?}");
    assert!(String::from_utf8_lossy(&help.stdout).contains("usage:"));

    let elsewhere = tempfile::tempdir().unwrap();
    script(
        &fixture.dir.path().join("bin/pg-spawnd"),
        r#"if [ "$2" = build-target ]; then printf '%s\n' "$FIXTURE_PLACEMENT"; fi"#,
    );
    let (status, rows, detail) = fixture
        .start_configured("script-root", "", &fixture.head, true, |cmd| {
            cmd.current_dir(elsewhere.path());
        })
        .finish();
    assert!(status.success(), "{detail}");
    assert_eq!(rows[0]["head"], fixture.head);
    assert!(fixture.dir.path().join("script-root.children").is_file());
}

#[test]
fn ordinary_checks_keep_the_caller_timeout_and_report_a_real_expiry() {
    let fixture = Fixture::new();
    let (status, _, detail) = fixture
        .native(&["data", "preflight-caller-timeout"], |_| {
            json!([["sleep", "5"], 0.15])
        })
        .finish();
    assert!(status.success(), "{detail}");
    assert_eq!(detail.trim(), "0.15");
    let (status, _, detail) = fixture
        .native(&["data", "preflight-caller-timeout"], |_| {
            json!([["cargo", "clippy"], 0.15])
        })
        .finish();
    assert!(status.success(), "{detail}");
    assert_eq!(detail.trim(), "null");
    let output = super::test_python::command()
        .env("PLANGRAPH_CI_BIN", env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(fixture.dir.path())
        .args([
            "-c",
            r#"
from pathlib import Path
import os
import sys
sys.path.insert(0, 'tools')
import preflight
preflight.CHECK_TIMEOUT = 0.15
assert preflight.run(['sleep', '5'], Path.cwd(), dict(os.environ)) == (
    1, 'check exceeded 0.15 second timeout\n')
"#,
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn staging_refusal_keeps_the_policy_failure_and_independent_checks() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    let scratch = root.join("scratch");
    fs::create_dir(&scratch).unwrap();
    fs::write(
        root.join("tools/checks/check_changelog_docs.py"),
        "print('independent policy check ran')\n",
    )
    .unwrap();
    let run = fixture.start_configured("stage-refused", "build", &fixture.head, true, |cmd| {
        cmd.env("TMPDIR", &scratch);
    });
    let active = run.row("active", "spawned");
    fs::rename(&scratch, root.join("former-scratch")).unwrap();
    fs::write(&scratch, "staging root is no longer a directory").unwrap();
    fixture.release("stage-refused");
    let terminal = run.row("terminal", "staging_failed");
    assert_eq!(terminal["request_id"], active["request_id"]);
    assert_eq!(terminal["exit_code"], 0);
    let (status, _, detail) = run.finish();
    assert_eq!(status.code(), Some(1), "{detail}");
    assert!(detail.contains("independent policy check ran"), "{detail}");
    assert!(detail.contains("FAIL policy"), "{detail}");
    assert!(!detail.contains("Traceback"), "{detail}");
}
