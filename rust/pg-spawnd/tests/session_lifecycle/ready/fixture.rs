use std::{fs, process::Command};

/// Exercise direct ready and its real evidence readers with a synthetic Claude process.
pub(super) fn ready_fixture(case: &str) -> (std::process::Output, tempfile::TempDir) {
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
    for dir in ["ops", launch, guard, projects, "proc"] {
        fs::create_dir_all(p(dir)).unwrap();
    }
    if case == "blocked-prompt" {
        fs::create_dir(p(&format!("{launch}/build.restart.md"))).unwrap();
    }
    let ready = "11111111-1111-1111-1111-111111111111";
    let peer = "22222222-2222-2222-2222-222222222222";
    let next = "33333333-3333-3333-3333-333333333333";
    let unrelated = "44444444-4444-4444-4444-444444444444";
    let now = SystemTime::now();
    let ts = now.duration_since(UNIX_EPOCH).unwrap().as_secs_f64();
    let quiet_since = now - Duration::from_secs(2400);
    let lease = match case {
        "unreadable-lease" => None,
        "bad-lease" => Some("{".to_owned()),
        "attended" => Some(json!({"until": ts + 120.0}).to_string()),
        _ => Some(json!({"until": ts - 120.0}).to_string()),
    };
    let transcript = match case {
        "unreadable-transcript" => None,
        "baseline-successor" => Some("{\"type\":\"assistant\"}\n".to_owned()),
        _ => Some("{}\n".to_owned()),
    };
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
    if case != "missing-mcp" {
        write("ops/mcp-fleet-abs.json", "{}");
    }
    let mut hosts = json!({"hosts":[{"name":"fixture-local","memory_floor_gib":0},
        {"name":"fixture-remote","ssh":"fixture-remote","memory_floor_gib":0}]});
    if case == "policy-refused" {
        hosts["refuse_roles"] = json!(["^build$"]);
    }
    write("ops/fleet-launch-policy.json", &hosts.to_string());
    let mut marker = json!({"v": 2, "session_id": ready, "cwd": root.path(), "ts": ts,
        "handoff": "handoff.md", "card": "handoff.card.md", "handoff_sha256": hash("checked"),
        "card_sha256": hash(if matches!(case, "bad-card" | "bad-card-alone") {"different"} else {card})});
    if matches!(
        case,
        "mixed-pair"
            | "stable-pair"
            | "aliased-prompt"
            | "aliased-card"
            | "retargeted-prompt"
            | "card-mtime"
    ) {
        marker["handoff_snapshot"] = json!("snapshot.md");
        marker["card_snapshot"] = json!("snapshot.card.md");
        write("snapshot.md", "checked");
        write("snapshot.card.md", card);
    }
    if case == "card-mtime" {
        fs::File::open(p("handoff.card.md"))
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1000))
            .unwrap();
    }
    if case == "mixed-pair" {
        write("snapshot.card.md", "replacement");
        write("handoff.md", "replacement");
    }
    let owner = if matches!(case, "recorded-owner" | "pending-owner") {
        peer
    } else {
        ready
    };
    let mut spec = json!({"session_id": owner, "cwd": root.path(), "seq": 1,
        "prompt_file": p("handoff.md"), "model": "fixture", "effort": "medium",
        "host": if case == "remote" {"fixture-remote"} else {"fixture-local"}});
    if case == "aliased-card" {
        spec["prompt_file"] = json!(p("handoff.card.md"));
    }
    if case == "retargeted-prompt" {
        write("ordinary.md", "ordinary");
        std::os::unix::fs::symlink("ordinary.md", p("prompt-link")).unwrap();
        spec["prompt_file"] = json!(p("prompt-link"));
    }
    if case == "legacy-committed-owner" {
        spec.as_object_mut().unwrap().remove("session_id");
        spec["session_name"] = json!("build-0001");
    }
    write("marker.json", &marker.to_string());
    write(&format!("{launch}/build.json"), &spec.to_string());
    if matches!(
        case,
        "pending-owner" | "stale-pending-owner" | "legacy-pending-owner"
    ) {
        let mut pending = spec.clone();
        let (pending_id, seq) = if case == "pending-owner" {
            (next, 2)
        } else {
            (peer, 0)
        };
        pending["session_id"] = json!(pending_id);
        pending["seq"] = json!(seq);
        if case == "legacy-pending-owner" {
            pending["session_id"] = serde_json::Value::Null;
            pending["session_name"] = json!("build-0001");
        }
        write(
            &format!("{launch}/build.pending.json"),
            &pending.to_string(),
        );
    }
    if case == "moved-target" {
        let mut moved = spec.clone();
        moved["host"] = json!("fixture-remote");
        write("moved.json", &moved.to_string());
    }
    let row = |id, name, status| {
        json!({"sessionId": id, "name": name, "status": status,
        "pid": std::process::id(), "startedAt": (ts * 1000.0) - 60_000.0})
    };
    let (name, status, busy_name) = match case {
        "newer" => ("build-0003", "idle", "build-0003"),
        "unknown-age" => ("build", "idle", "build"),
        "working" => ("build-0001", "working", "build-0001"),
        "retry-busy" | "retry-child-busy" | "lost-child" => ("build-0001", "idle", "renamed"),
        _ => ("build-0001", "idle", "build-0001"),
    };
    let outgoing = row(ready, "build-0002", "idle");
    let mut old = row(peer, name, status);
    if matches!(case, "unknown-age" | "missing-start") {
        old.as_object_mut().unwrap().remove("startedAt");
    }
    if case == "after-marker" {
        old["startedAt"] = json!((ts * 1000.0) + 1.0);
    }
    if matches!(case, "unrelated-successor" | "bound-ack") {
        write(
            &format!("{projects}/{unrelated}.jsonl"),
            r#"{"type":"assistant"}"#,
        );
    }
    if matches!(case, "corrupt-related-job" | "corrupt-unrelated-job") {
        fs::create_dir_all(p(".claude/jobs/corrupt")).unwrap();
        write(".claude/jobs/corrupt/state.json", "{");
        if case == "corrupt-related-job" {
            old["jobId"] = json!("corrupt");
        }
    }
    if case == "spawn-unavailable" {
        fs::create_dir_all(p(".qoder/entry")).unwrap();
        std::os::unix::fs::symlink("claude", p(".qoder/entry/claude")).unwrap();
    }
    if matches!(
        case,
        "linked-busy"
            | "linked-by-session"
            | "linked-by-daemon"
            | "linked-by-saved-session"
            | "interactive-roster-unreadable"
    ) {
        old["id"] = json!(if case == "linked-busy" {
            "fixture-job"
        } else {
            "different-job"
        });
        fs::create_dir_all(p(".claude/jobs/fixture-job")).unwrap();
        write("linked.jsonl", "{}\n");
        let mut job = json!({"linkScanPath": p("linked.jsonl")});
        if case == "linked-by-session" {
            job["sessionId"] = json!(peer);
        }
        if case == "linked-by-daemon" {
            fs::create_dir_all(p(".claude/daemon")).unwrap();
            let roster =
                json!({"workers":{"fixture-job":{"pid":std::process::id(),"sessionId":peer}}});
            write(".claude/daemon/roster.json", &roster.to_string());
        }
        if case == "interactive-roster-unreadable" {
            fs::create_dir_all(p(".claude/daemon/roster.json")).unwrap();
        }
        if case == "linked-by-saved-session" {
            fs::create_dir_all(p(&format!("{launch}/sessions"))).unwrap();
            let record = json!({"session_id":peer,"job_id":"fixture-job"});
            write(
                &format!("{launch}/sessions/build-0001.json"),
                &record.to_string(),
            );
        }
        write(".claude/jobs/fixture-job/state.json", &job.to_string());
    }
    if case == "daemon-gone" {
        old.as_object_mut().unwrap().remove("status");
        old["state"] = json!("working");
    }
    let mut busy = row(peer, busy_name, "working");
    if case == "child-unknown" {
        busy.as_object_mut().unwrap().remove("status");
        busy["name"] = json!("renamed");
    }
    if case == "unreadable-daemon" {
        fs::create_dir_all(p(".claude/daemon")).unwrap();
        busy.as_object_mut().unwrap().remove("status");
        busy["state"] = json!("working");
        busy["id"] = json!("fixture-job");
    }
    let mut started = row(next, "build-0003", "idle");
    started["kind"] = json!("background");
    started["id"] = json!(&next[..8]);
    started["cwd"] = json!(root.path());
    started["startedAt"] = json!((ts * 1000.0) + 60_000.0);
    let unrelated = row(unrelated, "other-0001", "idle");
    let blocker = row(next, "build-0003", "working");
    let claude = format!(
        r#"#!/bin/sh
case "$1" in
agents)
  case "{case}" in
  child-busy|child-unknown|retry-baseline|retry-child-busy|retry-union|unreadable-daemon|lost-child|late-activity|late-row)
    for record in spawn-state/runs/*/record.json; do
      if [ -f "$record" ]; then
        case "{case}" in
        child-busy|child-unknown) : > busy ;;
        unreadable-daemon) /bin/mkdir -p .claude/daemon/roster.json; : > busy ;;
        late-activity)
          if [ -f registered ]; then printf 'working\n' >> '{projects}/{peer}.jsonl'; fi
          : > registered ;;
        late-row)
          if [ -f scanned ]; then : > busy; fi
          if [ -f registered ]; then : > scanned; fi
          : > registered ;;
        *) : > registered ;;
        esac
      fi
    done
    ;;
  esac
  printf '['
  separator=
  if [ ! -f stopped ]; then printf '%s' '{outgoing}'; separator=,; fi
  show_peer=true
  case "{case}" in
  bad-card-alone) show_peer=false ;;
  retry-baseline|retry-child-busy|lost-child) if [ ! -f registered ]; then show_peer=false; fi ;;
  retry-union) if [ -f registered ] && [ ! -f launched ]; then show_peer=false; fi ;;
  esac
  if "$show_peer"; then
    printf '%s' "$separator"
    if [ -f busy ]; then printf '%s' '{busy}'; else printf '%s' '{old}'; fi
    separator=,
  fi
  if [ -f blocker ]; then printf '%s%s' "$separator" '{blocker}'; separator=,; fi
  case "{case}" in
  unrelated-successor|bound-ack) printf '%s%s' "$separator" '{unrelated}'; separator=, ;;
  esac
  if [ -f started ]; then printf '%s%s' "$separator" '{started}'; fi
  printf ']\n' ;;
--bg)
  first=false
  if [ ! -f launched ]; then first=true; fi
  printf '%s\n' "$@" >> launched
  if [ "{case}" = baseline-successor ]; then printf '%s\n' '{peer}'; exit 0; fi
  if [ "{case}" = unrelated-successor ]; then printf '%s\n' '44444444-4444-4444-4444-444444444444'; exit 0; fi
  if [ "{case}" = lost-child ] && [ "$first" = true ]; then : > busy; kill -KILL "$PPID"; exit 3; fi
  if [ "{case}" = retry-busy ]; then : > busy; exit 3; fi
  if [ "{case}" = retry-child-busy ] && [ "$first" = true ]; then : > busy; exit 3; fi
  if [ "{case}" = retry-baseline ] && [ "$first" = true ]; then exit 3; fi
  if [ "{case}" = retry-union ] && [ "$first" = true ]; then exit 3; fi
  if [ "{case}" = stable-pair ]; then
    printf 'replacement' > snapshot.md
    printf 'replacement' > snapshot.card.md
  fi
  : > started
  printf '%s\n' '{{"type":"assistant"}}' > '{projects}/{next}.jsonl'
  if [ "{case}" = bound-ack ]; then
    printf '%s\n' 'backgrounded 33333333' 'diagnostic 44444444-4444-4444-4444-444444444444'
  else
    printf '%s\n' '{next}'
  fi ;;
stop) printf '%s\n' "$2" >> stopped ;;
esac
"#
    );
    write_executable(p("claude"), claude);
    write_executable(p("ssh"), "#!/bin/sh\n: > ssh-called\nexit 1\n");
    if case == "moved-target" {
        fs::hard_link(exe, p("pg-spawnd-real")).unwrap();
        write_executable(
            p("launch-child"),
            format!("#!/bin/sh\n/bin/mv moved.json '{launch}/build.json'\nexec ./pg-spawnd-real \"$@\"\n"),
        );
    }
    let inbox = match case {
        "before-busy" => ": > busy",
        "before-blocker" => ": > blocker",
        "changed-card" => "printf 'replacement' > handoff.card.md",
        "changed-handoff" | "aliased-prompt" => "printf 'replacement' > handoff.md",
        "aliased-card" => "printf 'replacement' > handoff.card.md",
        "retargeted-prompt" => {
            "printf 'replacement' > handoff.md; /bin/ln -sfn handoff.md prompt-link"
        }
        "moved-target" => "/bin/mv launch-child pg-spawnd",
        _ => ":",
    };
    write_executable(p("plangraph"), format!("#!/bin/sh\n{inbox}\n"));
    fs::hard_link(exe, p("pg-spawnd")).unwrap();
    let out = Command::new("/bin/sh")
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", root.path())
        .env("FLEET_LOCAL_HOST", "fixture-local")
        .env("PLANGRAPH_FLEET_OPS", p("ops"))
        .env("PLANGRAPH_SPAWN_STATE", p("spawn-state"))
        .env("PLANGRAPH_PROC_ROOT", p("proc"))
        .current_dir(root.path())
        .args(["-c", "umask 022; exec \"$@\"", "fixture"])
        .arg(p("pg-spawnd"))
        .args(["session-lifecycle", "successor", "marker.json"])
        .output()
        .unwrap();
    (out, root)
}
