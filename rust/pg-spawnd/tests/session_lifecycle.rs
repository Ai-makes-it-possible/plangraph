//! Fleet boot recovery configuration through the spawner CLI.
#![cfg(target_os = "linux")]

use std::{fs, process::Command};

/// Missing fleet ops is diagnosed before boot recovery tries to read the role roster.
#[test]
fn boot_resume_reports_missing_ops_and_accepts_an_explicit_roles_file() {
    let fixture = tempfile::tempdir().unwrap();
    let ops = fixture.path().join("missing-ops");
    let state = fixture.path().join("state");
    let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    command
        .env_clear()
        .env("HOME", fixture.path())
        .env("PLANGRAPH_FLEET_OPS", &ops)
        .env("ROUTING_STATE_DIR", &state)
        .args(["session-lifecycle", "boot-resume"]);

    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("fleet ops directory"), "{stderr}");
    assert!(stderr.contains(ops.to_str().unwrap()), "{stderr}");
    assert!(stderr.contains("PLANGRAPH_FLEET_OPS"), "{stderr}");
    let alert = fs::read_to_string(state.join("inbox/L0.md")).unwrap();
    assert_eq!(alert.lines().count(), 1, "{alert}");
    assert!(alert.contains("fleet ops directory"), "{alert}");

    let roles = fixture.path().join("required-roles.json");
    fs::write(&roles, "[]").unwrap();
    let output = command
        .env("ROUTING_REQUIRED_ROLES", &roles)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");

    fs::create_dir(&ops).unwrap();
    fs::rename(&roles, ops.join("required-roles.json")).unwrap();
    let output = command
        .env_remove("ROUTING_REQUIRED_ROLES")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// The watchdog's call renders the same bytes as a recycle and keeps the output on failure.
#[test]
fn restart_prompt_command_uses_the_same_bytes_and_leaves_output_on_failure() {
    let fixture = tempfile::tempdir().unwrap();
    let path = |name: &str| fixture.path().join(name);
    let (original, output) = (path("brief.md"), path("restart.md"));
    fs::write(
        &original,
        "Restart from handoff /a.md. Run `resume-digest` first.\n\
         Restart from handoff /b.md. Run `plangraph resume-digest --role routing` first.\n\
         Role: x\nRestart from handoff /example.md is quoted here.\n",
    )
    .unwrap();
    fs::write(path("empty.md"), "").unwrap();
    fs::write(path("binary.md"), [0xff, 0xfe]).unwrap();
    let line =
        "Restart from handoff /new.md. Run `plangraph resume-digest --role routing` first.\n";
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .env_clear()
            .env("HOME", fixture.path())
            .current_dir(fixture.path())
            .args(["session-lifecycle", "restart-prompt", "--role", "routing"])
            .args(["--handoff", "/new.md", "--output", "restart.md"])
            .args(extra)
            .output()
            .unwrap()
    };
    let rendered = |extra: &[&str]| {
        let out = run(extra);
        assert!(out.status.success(), "{extra:?}: {out:?}");
        fs::read_to_string(&output).unwrap()
    };
    assert_eq!(
        rendered(&["--original", "brief.md"]),
        format!("{line}\nRole: x\nRestart from handoff /example.md is quoted here.\n")
    );
    assert_eq!(rendered(&[]), line);
    assert_eq!(rendered(&["--original", "empty.md"]), line);
    assert_eq!(rendered(&["--minimal"]), line);

    fs::write(&output, "previous").unwrap();
    for (extra, code, reason) in [
        (&["--original", "gone.md"][..], 1, "original_missing"),
        (&["--original", "binary.md"][..], 1, "original_unreadable"),
        (&["--original", "."][..], 1, "original_unreadable"),
        (&["--minimal", "--original", "brief.md"][..], 2, "usage:"),
        (&["--role", "other"][..], 2, "usage:"),
        (&["--unknown"][..], 2, "usage:"),
    ] {
        let out = run(extra);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(code), "{extra:?}: {stderr}");
        assert!(stderr.contains(reason), "{extra:?}: {stderr}");
        assert_eq!(
            fs::read_to_string(&output).unwrap(),
            "previous",
            "{extra:?}"
        );
    }
}

/// Exercise direct ready and its real evidence readers with a synthetic Claude process.
fn ready_fixture(case: &str) -> (std::process::Output, tempfile::TempDir) {
    use pg_worker_core::executable_test_support::write_executable;
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    let root = tempfile::tempdir_in(exe.parent().unwrap()).unwrap();
    let p = |name: &str| root.path().join(name);
    let projects = ".claude/projects/work";
    let launch = ".local/state/routing/launch";
    let guard = ".local/state/autoos/ctx-guard";
    for dir in ["ops", launch, guard, projects] {
        fs::create_dir_all(p(dir)).unwrap();
    }
    let ready = "11111111-1111-1111-1111-111111111111";
    let peer = "22222222-2222-2222-2222-222222222222";
    let next = "33333333-3333-3333-3333-333333333333";
    let now = SystemTime::now();
    let ts = now.duration_since(UNIX_EPOCH).unwrap().as_secs_f64();
    let quiet_since = now - Duration::from_secs(2400);
    let lease = match case {
        "unreadable-lease" => None,
        "bad-lease" => Some("{".to_owned()),
        "attended" => Some(json!({"until": ts + 120.0}).to_string()),
        _ => Some(json!({"until": ts - 120.0}).to_string()),
    };
    let transcript = (case != "unreadable-transcript").then(|| "{}\n".to_owned());
    for (path, body) in [
        (p(&format!("{guard}/{peer}.attended.json")), lease),
        (p(&format!("{projects}/{peer}.jsonl")), transcript),
    ] {
        if let Some(body) = body {
            fs::write(&path, body).unwrap();
            fs::File::open(path)
                .unwrap()
                .set_modified(quiet_since)
                .unwrap();
        } else {
            fs::create_dir(path).unwrap();
        }
    }
    let hash = |text: &str| format!("{:x}", Sha256::digest(text));
    let card = "# build card · build-0002 · 2026-01-01T00:00Z\n";
    let write = |path: &str, text: &str| fs::write(p(path), text).unwrap();
    write("handoff.md", "checked");
    write("handoff.card.md", card);
    write("ops/mcp-fleet-abs.json", "{}");
    let hosts = json!({"hosts":[{"name":"fixture-local","memory_floor_gib":0}]});
    write("ops/fleet-launch-policy.json", &hosts.to_string());
    let mut marker = json!({"v": 2, "session_id": ready, "cwd": root.path(), "ts": ts,
        "handoff": "handoff.md", "card": "handoff.card.md", "handoff_sha256": hash("checked"),
        "card_sha256": hash(if matches!(case, "bad-card" | "bad-card-alone") {"different"} else {card})});
    if matches!(case, "mixed-pair" | "stable-pair") {
        marker["handoff_snapshot"] = json!("snapshot.md");
        marker["card_snapshot"] = json!("snapshot.card.md");
        write("snapshot.md", "checked");
        write("snapshot.card.md", card);
    }
    if case == "mixed-pair" {
        write("snapshot.card.md", "replacement");
        write("handoff.md", "replacement");
    }
    let owner = if case == "recorded-owner" {
        peer
    } else {
        ready
    };
    let spec = json!({"session_id": owner, "cwd": root.path(),
        "prompt_file": p("handoff.md"), "model": "fixture", "effort": "medium",
        "host": if case == "remote" {"fixture-remote"} else {"fixture-local"}});
    write("marker.json", &marker.to_string());
    write(&format!("{launch}/build.json"), &spec.to_string());
    let row = |id, name, status| json!({"sessionId": id, "name": name, "status": status, "pid": std::process::id()});
    let (name, status, busy_name) = match case {
        "newer" => ("build-0003", "idle", "build-0003"),
        "unknown-age" => ("build", "idle", "build"),
        "working" => ("build-0001", "working", "build-0001"),
        "retry-busy" | "retry-child-busy" => ("build-0001", "idle", "renamed"),
        _ => ("build-0001", "idle", "build-0001"),
    };
    let outgoing = row(ready, "build-0002", "idle");
    let mut old = row(peer, name, status);
    if case == "linked-busy" {
        old["id"] = json!("fixture-job");
        fs::create_dir_all(p(".claude/jobs/fixture-job")).unwrap();
        write("linked.jsonl", "{}\n");
        let job = json!({"linkScanPath": p("linked.jsonl")});
        write(".claude/jobs/fixture-job/state.json", &job.to_string());
    }
    let busy = row(peer, busy_name, "working");
    let started = row(next, "build-0003", "idle");
    let blocker = row(next, "build-0003", "working");
    let claude = format!(
        r#"#!/bin/sh
case "$1" in
agents)
  if [ "{case}" = child-busy ] || [ "{case}" = retry-baseline ] || [ "{case}" = retry-child-busy ]; then
    for record in spawn-state/runs/*/record.json; do
      if [ -f "$record" ]; then
        if [ "{case}" = child-busy ]; then : > busy; else : > registered; fi
      fi
    done
  fi
  printf '['
  separator=
  if [ ! -f stopped ]; then printf '%s' '{outgoing}'; separator=,; fi
  if [ "{case}" != bad-card-alone ] && {{ {{ [ "{case}" != retry-baseline ] && [ "{case}" != retry-child-busy ]; }} || [ -f registered ]; }}; then
    printf '%s' "$separator"
    if [ -f busy ]; then printf '%s' '{busy}'; else printf '%s' '{old}'; fi
    separator=,
  fi
  if [ -f blocker ]; then printf '%s%s' "$separator" '{blocker}'; separator=,; fi
  if [ -f started ]; then printf '%s%s' "$separator" '{started}'; fi
  printf ']\n' ;;
--bg)
  first=false
  if [ ! -f launched ]; then first=true; fi
  printf '%s\n' "$@" >> launched
  if [ "{case}" = retry-busy ]; then : > busy; exit 3; fi
  if [ "{case}" = retry-child-busy ] && [ "$first" = true ]; then : > busy; exit 3; fi
  if [ "{case}" = retry-baseline ] && [ "$first" = true ]; then exit 3; fi
  if [ "{case}" = stable-pair ]; then
    printf 'replacement' > snapshot.md
    printf 'replacement' > snapshot.card.md
  fi
  : > started
  printf '%s\n' '{{"type":"assistant"}}' > '{projects}/{next}.jsonl'
  printf '%s\n' '{next}' ;;
stop) printf '%s\n' "$2" >> stopped ;;
esac
"#
    );
    write_executable(p("claude"), claude);
    let inbox = match case {
        "before-busy" => ": > busy",
        "before-blocker" => ": > blocker",
        "changed-card" => "printf 'replacement' > handoff.card.md",
        "changed-handoff" => "printf 'replacement' > handoff.md",
        _ => ":",
    };
    write_executable(p("plangraph"), format!("#!/bin/sh\n{inbox}\n"));
    fs::hard_link(exe, p("pg-spawnd")).unwrap();
    let out = Command::new(p("pg-spawnd"))
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", root.path())
        .env("FLEET_LOCAL_HOST", "fixture-local")
        .env("PLANGRAPH_FLEET_OPS", p("ops"))
        .env("PLANGRAPH_SPAWN_STATE", p("spawn-state"))
        .current_dir(root.path())
        .args(["session-lifecycle", "successor", "marker.json"])
        .output()
        .unwrap();
    (out, root)
}

/// An older live idle peer can remain running after a verified local successor starts.
#[test]
fn ready_leaves_the_older_idle_peer_running() {
    let (out, root) = ready_fixture("idle");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(stdout.contains("successor 33333333"), "{out:?}");
    assert!(stdout.contains("left idle session 22222222"), "{out:?}");
    let stopped = fs::read_to_string(root.path().join("stopped")).unwrap();
    assert_eq!(stopped, "11111111\n");
}

/// A refusal reports the blocker and leaves both sessions untouched.
fn assert_refused(case: &str) {
    let (why, starts) = match case {
        "changed-card" | "changed-handoff" | "mixed-pair" | "bad-card-alone" => {
            ("ready pair changed", 0)
        }
        "before-blocker" => ("live session 33333333", 0),
        "retry-busy" | "retry-child-busy" => ("live session 22222222", 1),
        _ => ("live session 22222222", 0),
    };
    let (out, root) = ready_fixture(case);
    let output = [out.stdout, out.stderr].concat();
    let output = String::from_utf8_lossy(&output);
    assert!(output.contains(why), "{output}");
    let launches = fs::read_to_string(root.path().join("launched")).unwrap_or_default();
    assert_eq!(launches.matches("--bg").count(), starts);
    assert!(!root.path().join("stopped").exists());
    assert!(!output.contains("left idle session"), "{output}");
    if case == "retry-busy" {
        let prompt = fs::read_to_string(
            root.path()
                .join(".local/state/routing/launch/build.restart.md"),
        )
        .unwrap();
        assert!(prompt.lines().any(|line| line == "checked"), "{prompt}");
    }
}

macro_rules! ready_refusals {
    ($($test:ident: $case:literal,)*) => {$(
        #[test]
        fn $test() {
            assert_refused($case);
        }
    )*};
}
ready_refusals! {
    ready_refuses_a_newer_peer: "newer",
    ready_refuses_a_working_peer: "working",
    ready_refuses_an_attended_peer: "attended",
    ready_refuses_unknown_peer_age: "unknown-age",
    ready_refuses_an_unreadable_transcript: "unreadable-transcript",
    ready_refuses_an_unreadable_lease: "unreadable-lease",
    ready_refuses_a_malformed_lease: "bad-lease",
    ready_requires_a_verified_card: "bad-card",
    ready_keeps_the_remote_role_refusal: "remote",
    ready_rechecks_the_peer_before_launch: "before-busy",
    ready_refuses_a_changed_card: "changed-card",
    ready_refuses_a_changed_handoff: "changed-handoff",
    ready_rechecks_the_peer_before_retry: "retry-busy",
    ready_refuses_an_older_recorded_owner: "recorded-owner",
    ready_rechecks_the_peer_at_child_launch: "child-busy",
    ready_rechecks_a_renamed_peer_admitted_by_the_child_before_retry: "retry-child-busy",
    ready_refuses_a_recent_job_transcript: "linked-busy",
    ready_refuses_to_mix_snapshots_and_originals: "mixed-pair",
    ready_refuses_an_invalid_pair_without_peers: "bad-card-alone",
    ready_reports_no_waiver_when_another_peer_blocks: "before-blocker",
}

/// The record keeps the checked pair even when the ready source is overwritten during launch.
#[test]
fn ready_successor_keeps_stable_copies() {
    let (out, root) = ready_fixture("stable-pair");
    assert!(out.status.success(), "{out:?}");
    let path = root.path().join(".local/state/routing/launch/build.json");
    let spec: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let handoff = fs::read_to_string(spec["handoff"].as_str().unwrap()).unwrap();
    let card = fs::read_to_string(spec["card"].as_str().unwrap()).unwrap();
    assert_eq!(handoff, "checked");
    assert_eq!(card, "# build card · build-0002 · 2026-01-01T00:00Z\n");
}

/// The child admission sample supplies the baseline for an unsuccessful first launch.
#[test]
fn ready_uses_the_admitted_peer_as_the_retry_baseline() {
    let (out, root) = ready_fixture("retry-baseline");
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("successor 33333333"), "{stdout}");
    assert_eq!(
        stdout.matches("left idle session 22222222").count(),
        1,
        "{stdout}"
    );
    let launches = fs::read_to_string(root.path().join("launched")).unwrap();
    assert_eq!(launches.matches("--bg").count(), 2);
}
