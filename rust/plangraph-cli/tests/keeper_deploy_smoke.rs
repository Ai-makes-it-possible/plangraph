#![cfg(unix)]

use pg_worker_core::executable_test_support::write_executable;
use serde_json::json;
use std::{fs, path::Path, process::Command};

fn git(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(repo)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResultMode {
    Success,
    SmokeFailure,
    LiveClaim,
    SchemaChange,
}

/// Perform a keeper/spawner drop-in deployment against an isolated user manager and Keeper client.
fn deploy(mode: ResultMode) {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let before = root.join("before");
    let after = root.join("after");
    let origin = root.join("origin");
    let tools = root.join("tools");
    for dir in [&before, &after, &origin, &tools] {
        fs::create_dir(dir).unwrap();
    }
    for repo in [&before, &after, &origin] {
        git(repo, &["init", "-qb", "main"]);
        fs::write(repo.join("decisions.md"), "| D-1 | fixture |\n").unwrap();
        git(repo, &["add", "decisions.md"]);
        git(repo, &["commit", "-qm", "seed"]);
    }
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    fs::create_dir_all(after.join("deploy/systemd")).unwrap();
    for path in [
        "deploy/manifest.toml",
        "deploy/systemd/plangraph-keeper.service",
    ] {
        fs::copy(source.join(path), after.join(path)).unwrap();
    }
    git(&after, &["add", "deploy"]);
    if mode == ResultMode::SchemaChange {
        let schema = "src/plangraph/keeper/schema_pg.py";
        fs::create_dir_all(after.join(schema).parent().unwrap()).unwrap();
        fs::copy(source.join(schema), after.join(schema)).unwrap();
        git(&after, &["add", schema]);
    }
    git(&after, &["commit", "-qm", "deploy Keeper unit"]);
    git(
        &after,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    let drop_in = root.join("live.conf");
    let candidate = root.join("candidate.conf");
    fs::write(&drop_in, before.to_str().unwrap()).unwrap();
    fs::write(&candidate, after.to_str().unwrap()).unwrap();
    let config_dir = root.join(".config/plangraph");
    fs::create_dir_all(&config_dir).unwrap();
    let host = |id: &str, aliases: &[&str]| {
        json!({
            "id": id, "aliases": aliases, "transport": "local", "os": "linux",
            "state_dir": root.join(id),
            "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1, "mem_floor_mb": 1},
            "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1, "roles": ["orchestrate"],
            "repos": {"plangraph": {"root": after, "worktrees_root": root.join("lanes"),
                "remote": "origin", "import_roots": [], "cache_env": {}}}
        })
    };
    fs::write(
        config_dir.join("hosts.json"),
        json!({"version": 1, "self": "fixture-local", "hosts": [
            host("fixture-primary", &[]),
            host("fixture-builder", &["fixture-local"]),
            host("fixture-peer", &[]),
        ]})
        .to_string(),
    )
    .unwrap();
    write_executable(
        tools.join("systemctl"),
        r#"#!/bin/sh
set -eu
case "$2" in
  show) if [ "$4" = InvocationID ]; then printf 'fixture-invocation\n'; else /usr/bin/head -n 1 "$HOME/live.conf"; fi;;
  daemon-reload|restart) printf '%s %s\n' "$2" "${3:-}" >> "$HOME/trace";;
  *) exit 99;;
esac
"#,
    );
    write_executable(
        tools.join("probe"),
        r#"#!/bin/sh
set -eu
[ "$1" = keeper ] && [ "$2" = --as ]
printf '%s\n' "$4" >> "$HOME/trace"
case "$4" in
  whoami) printf '%s\n' '{"role":"router","projects":[]}' ;;
  snapshot) if [ -e "$HOME/live-claim" ]; then
    printf '%s\n' '{"head_seq":42,"items":[{"state":"claimed","lease_until":"2999-01-01T00:00:00Z"}]}'
  else
    printf '%s\n' '{"head_seq":42,"items":[]}'
  fi;;
  claim) [ ! -e "$HOME/refuse-claim" ];;
  release) ;;
  close-merged) [ "$7" = --from-open ] && [ "$#" = 7 ];;
  *) exit 99;;
esac
"#,
    );
    if mode == ResultMode::SmokeFailure {
        fs::write(root.join("refuse-claim"), "").unwrap();
    }
    if mode == ResultMode::LiveClaim {
        fs::write(root.join("live-claim"), "").unwrap();
    }
    let config = root.join("deploy.json");
    fs::write(
        &config,
        json!({
            "previous_checkout": before, "checkout": after,
            "drop_in": drop_in, "candidate_drop_in": candidate,
            "spawner_service": "fixture-spawner.service",
            "client": tools.join("probe"), "claim_role": "build", "probe_item": "fixture:PROBE",
            "close_role": "router", "close_item": "fixture:CLOSE", "decision": "D-1",
            "decisions_path": "decisions.md"
        })
        .to_string(),
    )
    .unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command.env_clear().env("HOME", root).env(
        "PATH",
        std::env::join_paths([tools.as_path(), Path::new("/usr/bin")]).unwrap(),
    );
    if mode == ResultMode::SmokeFailure {
        command.args(["keeper-restart", "--deploy"]).arg(config);
    } else {
        let head = Command::new("git")
            .current_dir(&after)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        let head = String::from_utf8_lossy(&head.stdout);
        command
            .env("PG_KEEPER_DEPLOY_CONFIG", &config)
            .args([
                "land-train",
                "deploy-host",
                "--op",
                "install",
                "--unit",
                "plangraph-keeper.service",
                "--repo",
            ])
            .arg(&after)
            .args(["--rev", head.trim()]);
    }
    let result = command.output().unwrap();
    let trace = fs::read_to_string(root.join("trace")).unwrap_or_default();
    if matches!(mode, ResultMode::LiveClaim | ResultMode::SchemaChange) {
        assert_eq!(result.status.code(), Some(3), "{result:?}");
        let reason = if mode == ResultMode::LiveClaim {
            "live claims"
        } else {
            "schema changed"
        };
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(reason),
            "{result:?}"
        );
        assert!(!trace.contains("restart"), "{trace}");
        assert_eq!(
            fs::read_to_string(drop_in).unwrap(),
            before.to_str().unwrap()
        );
    } else if mode == ResultMode::SmokeFailure {
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains("claim probe"));
        assert_eq!(
            fs::read_to_string(drop_in).unwrap(),
            before.to_str().unwrap()
        );
        assert_eq!(trace.matches("restart plangraph-keeper.service").count(), 2);
        assert_eq!(trace.matches("restart fixture-spawner.service").count(), 2);
        assert!(!trace.contains("close-merged"));
    } else {
        assert!(result.status.success(), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stdout).contains("fixture-invocation"));
        let applied = fs::read_to_string(drop_in).unwrap();
        assert_eq!(applied.lines().next(), after.to_str());
        assert!(
            applied.contains("PG_LANDING_HOSTS=%h/.config/plangraph/hosts.json"),
            "{applied}"
        );
        assert_eq!(
            trace.lines().collect::<Vec<_>>(),
            [
                "whoami",
                "snapshot",
                "daemon-reload ",
                "restart plangraph-keeper.service",
                "restart fixture-spawner.service",
                "claim",
                "release",
                "close-merged"
            ]
        );
    }
}

#[test]
fn successful_smoke_after_both_restarts_keeps_the_candidate_drop_in() {
    deploy(ResultMode::Success);
}

#[test]
fn keeper_that_refuses_claims_restores_the_previous_drop_in_and_restarts_it() {
    deploy(ResultMode::SmokeFailure);
}

#[test]
fn keeper_deploy_refuses_a_live_claim_before_restarting() {
    deploy(ResultMode::LiveClaim);
}

/// A changed registry setting still requires a same-schema deployment.
#[test]
fn keeper_deploy_refuses_a_schema_change_before_restarting() {
    deploy(ResultMode::SchemaChange);
}
