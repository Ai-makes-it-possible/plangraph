#[path = "fixture/claude.rs"]
mod claude;
#[path = "fixture/repair.rs"]
mod repair;

use std::fs;

/// Exercise direct ready and its real evidence readers with a synthetic Claude process.
pub(super) fn ready_fixture(case: &str) -> (std::process::Output, tempfile::TempDir) {
    use pg_worker_core::executable_test_support::write_executable;
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::time::{Duration, UNIX_EPOCH};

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
    if matches!(case, "spawn-unavailable" | "permissive-umask") {
        fs::write(
            p(&format!("{launch}/build.restart.md")),
            "previous restart prompt\n",
        )
        .unwrap();
    }
    if case == "reserved-launch-name" {
        let sessions = p(&format!("{launch}/sessions"));
        fs::create_dir_all(&sessions).unwrap();
        fs::write(
            sessions.join("build-0001.json"),
            r#"{"session_id":"22222222-2222-2222-2222-222222222222"}"#,
        )
        .unwrap();
        fs::write(
            sessions.join("build-0003.json"),
            r#"{"session_id":"saved"}"#,
        )
        .unwrap();
    }
    let ready = "11111111-1111-1111-1111-111111111111";
    let peer = "22222222-2222-2222-2222-222222222222";
    let next = "33333333-3333-3333-3333-333333333333";
    let unrelated = "44444444-4444-4444-4444-444444444444";
    let now = repair::ready_time(case);
    let ts = now.duration_since(UNIX_EPOCH).unwrap().as_secs_f64();
    let quiet_since = now - Duration::from_secs(2400);
    let lease = match case {
        "unreadable-lease" => None,
        "bad-lease" => Some("{".to_owned()),
        "attended" => Some(json!({"until": ts + 120.0}).to_string()),
        _ => Some(json!({"until": ts - 120.0}).to_string()),
    };
    let answer = r#"{"type":"assistant","message":{"content":"answer"}}"#;
    let transcript = match case {
        "unreadable-transcript" => None,
        "baseline-successor" => Some(format!("{answer}\n")),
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
    let card = repair::card(case);
    let write = |path: &str, text: &str| fs::write(p(path), text).unwrap();
    if case == "linked-confirmation" {
        let state = json!({"sessionId": next, "linkScanPath": p("linked.jsonl")});
        write("linked-job.json", &format!("{state}\n"));
    }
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
            | "missing-original-handoff"
            | "missing-original-card"
            | "two-handoffs"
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
        "host": if matches!(case, "remote" | "remote-alone") {"fixture-remote"} else {"fixture-local"}});
    if matches!(case, "aliased-card" | "missing-original-card") {
        spec["prompt_file"] = json!(p("handoff.card.md"));
    }
    if case.starts_with("missing-original-") || case == "two-handoffs" {
        let source = if case.ends_with("card") {
            "handoff.card.md"
        } else {
            "handoff.md"
        };
        fs::remove_file(p(source)).unwrap();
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
        "decorated-saved-job" => ("build-0001 a title", "idle", "build-0001 a title"),
        "retry-busy" | "retry-child-busy" | "lost-child" => ("build-0001", "idle", "renamed"),
        _ => ("build-0001", "idle", "build-0001"),
    };
    let mut outgoing = row(ready, "build-0002", "idle");
    repair::digest_worker(case, root.path(), &mut outgoing, ready);
    let mut old = row(peer, name, status);
    let stranded_worker = repair::closing_worker(case, root.path(), peer, &mut old);
    repair::set_previous_process(case, root.path(), &mut old);
    if matches!(case, "unknown-age" | "missing-start") {
        old.as_object_mut().unwrap().remove("startedAt");
    }
    if case == "after-marker" {
        old["startedAt"] = json!((ts * 1000.0) + 1.0);
    }
    if matches!(case, "unrelated-successor" | "bound-ack") || case.starts_with("stale-job-") {
        write(&format!("{projects}/{unrelated}.jsonl"), answer);
    }
    if matches!(case, "labeled-successor" | "roster-successor")
        || case.starts_with("stale-job-")
        || case.starts_with("identity-")
    {
        write(".local/state/routing/session-seq", "2");
    }
    if case.starts_with("stale-job-") {
        super::write_stale_job(root.path(), unrelated, case, quiet_since);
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
    if case == "missing-job-state" {
        old["jobId"] = json!("fixture-job");
        fs::create_dir_all(p(".claude/jobs/fixture-job")).unwrap();
    }
    if case == "late-link" {
        old["jobId"] = json!("fixture-job");
        fs::create_dir_all(p(".claude/jobs/fixture-job")).unwrap();
        let quiet = p(&format!("{projects}/{peer}.jsonl"));
        write(
            ".claude/jobs/fixture-job/state.json",
            &json!({"linkScanPath":quiet}).to_string(),
        );
        write(
            "new-link.json",
            &json!({"linkScanPath":p("new-link.jsonl")}).to_string(),
        );
        write("new-link.jsonl", "{}\n");
    }
    if matches!(
        case,
        "linked-busy"
            | "linked-by-session"
            | "linked-by-daemon"
            | "linked-by-saved-session"
            | "decorated-saved-job"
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
        if matches!(case, "linked-by-saved-session" | "decorated-saved-job") {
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
    let successor = repair::reported_successor(case, next, peer, unrelated);
    started["sessionId"] = json!(successor);
    started["kind"] = json!("background");
    started["id"] = json!(&next[..8]);
    repair::decorate_started(case, &mut started);
    started["cwd"] = if case == "identity-other-checkout" {
        json!(p("other"))
    } else {
        json!(root.path())
    };
    started.as_object_mut().unwrap().remove("startedAt");
    let mut second = started.clone();
    if case == "two-handoffs" {
        second.as_object_mut().unwrap().remove("jobId");
    }
    second["sessionId"] = json!(unrelated);
    second["id"] = json!(&unrelated[..8]);
    let mut second = second.to_string();
    assert_eq!(second.pop(), Some('}'));
    let mut started = started.to_string();
    assert_eq!(started.pop(), Some('}'));
    let unrelated = row(
        if case == "identity-baseline" {
            next
        } else {
            unrelated
        },
        "other-0001",
        "idle",
    );
    let stale_ms = (ts * 1000.0) as u64 - 60_000;
    let blocker = row(next, "build-0003", "working");
    let claude = claude::Script {
        case,
        projects,
        peer,
        next,
        successor,
        started: &started,
        second: &second,
        outgoing: &outgoing,
        old: &old,
        busy: &busy,
        blocker: &blocker,
        unrelated: &unrelated,
        stale_ms,
    };
    write_executable(p("claude"), claude.render());
    write_executable(p("ssh"), "#!/bin/sh\n: > ssh-called\nexit 1\n");
    if case == "moved-target" {
        fs::hard_link(exe, p("pg-spawnd-real")).unwrap();
        write_executable(
            p("launch-child"),
            format!("#!/bin/sh\n/bin/mv moved.json '{launch}/build.json'\nexec ./pg-spawnd-real \"$@\"\n"),
        );
    }
    repair::prepare(case, root.path(), exe);
    let inbox = match case {
        "before-busy" => ": > busy",
        "before-blocker" => ": > blocker",
        "symlink-originals-changed" => "printf 'replacement' > target.md",
        "changed-card" => "printf 'replacement' > handoff.card.md",
        "changed-handoff" | "aliased-prompt" => "printf 'replacement' > handoff.md",
        "aliased-card" => "printf 'replacement' > handoff.card.md",
        "retargeted-prompt" => {
            "printf 'replacement' > handoff.md; /bin/ln -sfn handoff.md prompt-link"
        }
        "moved-target"
        | "parent-vanished"
        | "identity-reservation-observed"
        | "identity-reservation-failed-setup" => "/bin/mv launch-child pg-spawnd",
        _ => ":",
    };
    write_executable(p("plangraph"), format!("#!/bin/sh\n{inbox}\n"));
    repair::prepare_review_case(case, root.path(), next, ready);
    fs::hard_link(exe, p("pg-spawnd")).unwrap();
    let mut command = repair::command(root.path(), case == "permissive-umask");
    command.args(["session-lifecycle", "successor", "marker.json"]);
    if case.starts_with("identity-") && case != "identity-late-listed" {
        command.env("FLEET_RESOLVE_BUDGET", "0.5");
    }
    if case == "reserved-launch-name" {
        command.env("FLEET_SESSION_SEQ", "1");
    }
    let out = command.output().unwrap();
    if let Some(mut worker) = stranded_worker {
        let _ = worker.kill();
        worker.wait().unwrap();
    }
    let out = match case {
        "two-handoffs" => repair::second_handover(command, out, root.path(), marker, next),
        "ordinary-respawn" => repair::ordinary_respawn(out, root.path()),
        "numbered-resume" => repair::numbered_resume(out, root.path()),
        _ => out,
    };
    (out, root)
}
