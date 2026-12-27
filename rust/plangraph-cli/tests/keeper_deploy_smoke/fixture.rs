use super::*;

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
pub(super) enum ResultMode {
    Success,
    MissingNativeRefresh,
    ClaimAndNativeRefreshFailure,
    SmokeFailure,
    #[cfg(target_os = "linux")]
    NativeSmokeFailure,
    #[cfg(target_os = "linux")]
    NativeClaimDuringReload,
    CandidateDown,
    UnreleasedProbe,
    LiveClaim,
    ClaimDuringReload,
    LargeSnapshot,
    SchemaChange,
}

/// Perform a keeper/spawner drop-in deployment against an isolated user manager and Keeper client.
pub(super) fn deploy(mode: ResultMode) {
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
        let contents = fs::read(source.join(path)).unwrap();
        fs::write(after.join(path), contents).unwrap();
    }
    git(&after, &["add", "deploy"]);
    if mode == ResultMode::SchemaChange {
        let schema = "src/plangraph/keeper/schema_pg.py";
        fs::create_dir_all(after.join(schema).parent().unwrap()).unwrap();
        let contents = fs::read(source.join(schema)).unwrap();
        fs::write(after.join(schema), contents).unwrap();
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
    #[cfg(target_os = "linux")]
    let native = matches!(
        mode,
        ResultMode::NativeSmokeFailure | ResultMode::NativeClaimDuringReload
    )
    .then(|| native::Fixture::new(root));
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
  show) if [ "$4" = InvocationID ]; then
      if [ -e "$HOME/candidate-started" ]; then printf 'fixture-invocation\n'; else printf 'previous-invocation\n'; fi
    elif [ -e "$HOME/native-pid" ]; then
      case "$4" in
        MainPID) cat "$HOME/native-pid" ;;
        ExecStart)
          image="$HOME/.local/bin/plangraph"
          [ ! -e "$HOME/zzzzzzz-keeper-rollback.conf" ] || image="$HOME/live.before-deploy-program"
          printf '{ path=%s ; argv[]=%s ; }\n' "$image" "$image" ;;
        *) exit 95 ;;
      esac
    else /usr/bin/head -n 1 "$HOME/live.conf"; fi;;
  daemon-reload|restart)
    printf '%s %s\n' "$2" "${3:-}" >> "$HOME/trace"
    if [ "$2" = restart ] && [ "${3:-}" = plangraph-keeper.service ] && [ -e "$HOME/native-pid" ]; then
      grep -Fx "\"$HOME/live.before-deploy\"" "$HOME/.local/state/plangraph/keeper-deploy-journal.json" >/dev/null
      [ -f "$HOME/live.before-deploy" ]
      kill "$(cat "$HOME/native-pid")"
      image="$HOME/.local/bin/plangraph"
      if [ -e "$HOME/zzzzzzz-keeper-rollback.conf" ]; then
        grep -F "ExecStart=:\"$HOME/live.before-deploy-program\" \"60\"" "$HOME/zzzzzzz-keeper-rollback.conf" >/dev/null
        image="$HOME/live.before-deploy-program"
      fi
      /usr/bin/setsid "$image" 60 </dev/null >/dev/null 2>&1 &
      echo "$!" > "$HOME/native-pid"
    fi
    if [ "$(/usr/bin/head -n 1 "$HOME/live.conf")" = "$HOME/after" ]; then
      if [ "$2" = daemon-reload ] && [ -e "$HOME/claim-on-reload" ]; then
        : > "$HOME/live-claim"
      fi
      if [ "$2" = restart ] && [ "$3" = plangraph-keeper.service ] && [ -e "$HOME/fail-candidate" ]; then
        : > "$HOME/keeper-down"
      fi
      if [ "$2" = restart ] && [ "$3" = plangraph-keeper.service ]; then
        : > "$HOME/candidate-started"
      fi
    fi;;
  *) exit 99;;
esac
"#,
    );
    let startup = "keeper: native merge refresh installed\n";
    fs::write(root.join("previous-invocation.journal"), startup).unwrap();
    fs::write(
        root.join("fixture-invocation.journal"),
        if matches!(
            mode,
            ResultMode::MissingNativeRefresh | ResultMode::ClaimAndNativeRefreshFailure
        ) {
            "keeper: legacy launch\n"
        } else {
            startup
        },
    )
    .unwrap();
    write_executable(
        tools.join("journalctl"),
        r#"#!/bin/sh
set -eu
[ "$*" = "--user --quiet --no-pager --user-unit=plangraph-keeper.service --output=cat --lines=1 $7 MESSAGE=keeper: native merge refresh installed" ]
case "$7" in
  _SYSTEMD_INVOCATION_ID=*) invocation=${7#*=};;
  *) exit 99;;
esac
/usr/bin/grep -Fx 'keeper: native merge refresh installed' "$HOME/$invocation.journal" || [ "$?" = 1 ]
"#,
    );
    write_executable(
        tools.join("probe"),
        r#"#!/bin/sh
set -eu
[ "$1" = keeper ] && [ "$2" = --as ]
printf '%s\n' "$4" >> "$HOME/trace"
[ ! -e "$HOME/keeper-down" ] || exit 75
case "$4" in
  whoami) printf '%s\n' '{"role":"router","projects":[]}' ;;
  snapshot) if [ -e "$HOME/live-claim" ]; then
    printf '%s\n' '{"head_seq":42,"items":[{"state":"claimed","lease_until":"2999-01-01T00:00:00Z"}]}'
  elif [ -e "$HOME/large-snapshot" ]; then
    /usr/bin/cat "$HOME/large-snapshot"
  else
    printf '%s\n' '{"head_seq":42,"items":[]}'
  fi;;
  claim) [ ! -e "$HOME/refuse-claim" ];;
  release) if [ -e "$HOME/refuse-release" ]; then
    : > "$HOME/live-claim"
    exit 1
  fi;;
  close-merged) [ "$7" = --from-open ] && [ "$#" = 7 ];;
  *) exit 99;;
esac
"#,
    );
    let marker = match mode {
        #[cfg(target_os = "linux")]
        ResultMode::NativeSmokeFailure => Some("refuse-claim"),
        #[cfg(target_os = "linux")]
        ResultMode::NativeClaimDuringReload => Some("claim-on-reload"),
        ResultMode::SmokeFailure | ResultMode::ClaimAndNativeRefreshFailure => Some("refuse-claim"),
        ResultMode::CandidateDown => Some("fail-candidate"),
        ResultMode::UnreleasedProbe => Some("refuse-release"),
        ResultMode::LiveClaim => Some("live-claim"),
        ResultMode::ClaimDuringReload => Some("claim-on-reload"),
        _ => None,
    };
    if let Some(marker) = marker {
        fs::write(root.join(marker), "").unwrap();
    }
    if mode == ResultMode::LargeSnapshot {
        let items: Vec<_> = (0..6021)
            .map(|n| {
                json!({"key": format!("fixture:{n}"), "state": "open",
                "description": "x".repeat(2700)})
            })
            .collect();
        let snapshot = serde_json::to_vec(&json!({"head_seq":42,"items":items})).unwrap();
        assert!(snapshot.len() > 15 * 1024 * 1024);
        fs::write(root.join("large-snapshot"), snapshot).unwrap();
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
    let smoke_failure = matches!(
        mode,
        ResultMode::SmokeFailure
            | ResultMode::CandidateDown
            | ResultMode::UnreleasedProbe
            | ResultMode::ClaimAndNativeRefreshFailure
    ) || cfg!(target_os = "linux") && root.join("native-pid").is_file();
    if smoke_failure {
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
    #[cfg(target_os = "linux")]
    if mode == ResultMode::NativeClaimDuringReload {
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("live claims"),
            "{result:?}"
        );
        assert!(!trace.contains("restart"), "{trace}");
        assert_eq!(
            fs::read_to_string(&drop_in).unwrap(),
            before.to_str().unwrap()
        );
        native.as_ref().unwrap().assert_rollback_launcher(&tools);
        assert!(!drop_in.with_extension("before-deploy").exists());
        return;
    }
    if matches!(
        mode,
        ResultMode::LiveClaim | ResultMode::ClaimDuringReload | ResultMode::SchemaChange
    ) {
        assert_eq!(result.status.code(), Some(3), "{result:?}");
        let reason = if mode == ResultMode::SchemaChange {
            "schema changed"
        } else {
            "live claims"
        };
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(reason),
            "{result:?}"
        );
        assert!(!trace.contains("restart"), "{trace}");
        assert_eq!(
            fs::read_to_string(&drop_in).unwrap(),
            before.to_str().unwrap()
        );
        if mode == ResultMode::ClaimDuringReload {
            assert_eq!(trace.matches("snapshot").count(), 2, "{trace}");
            assert_eq!(trace.matches("daemon-reload").count(), 2, "{trace}");
        }
    } else if smoke_failure || mode == ResultMode::MissingNativeRefresh {
        let code = if smoke_failure { 1 } else { 3 };
        assert_eq!(result.status.code(), Some(code), "{result:?}");
        let reason = match mode {
            ResultMode::MissingNativeRefresh => {
                "keeper_native_refresh_missing invocation=fixture-invocation"
            }
            ResultMode::UnreleasedProbe => "release probe",
            _ => "claim probe",
        };
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(reason), "{stderr}");
        assert!(
            stderr.contains("restored previous Keeper checkout and drop-in"),
            "{stderr}"
        );
        assert_eq!(
            fs::read_to_string(&drop_in).unwrap(),
            before.to_str().unwrap()
        );
        assert_eq!(trace.matches("restart plangraph-keeper.service").count(), 2);
        assert_eq!(trace.matches("restart fixture-spawner.service").count(), 2);
        assert_eq!(trace.matches("snapshot").count(), 2, "{trace}");
        if smoke_failure {
            assert!(!trace.contains("close-merged"));
            assert!(
                !stderr.contains("keeper_native_refresh_missing"),
                "{stderr}"
            );
        }
    } else {
        assert!(result.status.success(), "{result:?}");
        assert_eq!(result.stdout, b"fixture-invocation\n", "{result:?}");
        let applied = fs::read_to_string(&drop_in).unwrap();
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
                "whoami",
                "snapshot",
                "restart plangraph-keeper.service",
                "restart fixture-spawner.service",
                "claim",
                "release",
                "close-merged"
            ]
        );
    }
    assert!(!drop_in.with_extension("before-deploy").exists(), "{trace}");
    #[cfg(target_os = "linux")]
    if let Some(native) = &native {
        native.assert_restored();
    }
}
