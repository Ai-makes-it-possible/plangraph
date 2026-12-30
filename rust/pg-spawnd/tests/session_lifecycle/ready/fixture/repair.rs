use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Child, Command, Output, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

/// Point the drill-down at the mutable original in the later-respawn fixture.
pub(super) fn card(case: &str) -> &'static str {
    if case == "ordinary-respawn" {
        "# build card · build-0002 · 2026-01-01T00:00Z\n## Drill-down\n- handoff `handoff.md`\n"
    } else {
        "# build card · build-0002 · 2026-01-01T00:00Z\n"
    }
}

/// Make the roster row depend on a verified daemon worker for its liveness.
pub(super) fn closing_worker(
    case: &str,
    root: &Path,
    peer: &str,
    row: &mut Value,
) -> Option<Child> {
    if !matches!(case, "closing-unmapped" | "closing-remapped-fallback") {
        return None;
    }
    row["id"] = json!("fixture-job");
    let child = if case == "closing-remapped-fallback" {
        Some(Command::new("/bin/sleep").arg("30").spawn().unwrap())
    } else {
        row["pid"] = json!(i32::MAX);
        None
    };
    let worker_pid = child.as_ref().map_or_else(std::process::id, Child::id);
    fs::create_dir_all(root.join(".claude/daemon")).unwrap();
    fs::create_dir_all(root.join(".claude/jobs/fixture-job")).unwrap();
    fs::write(root.join(".claude/jobs/fixture-job/state.json"), "{}").unwrap();
    let worker = json!({"workers":{"fixture-job":{"pid":worker_pid,"sessionId":peer}}});
    fs::write(root.join(".claude/daemon/roster.json"), worker.to_string()).unwrap();
    child
}

/// Start an isolated fixture command with only synthetic paths.
pub(super) fn command(root: &Path, permissive_umask: bool) -> Command {
    let startup = if permissive_umask {
        "umask 000; exec \"$@\""
    } else {
        "umask 022; exec \"$@\""
    };
    let mut command = Command::new("/bin/sh");
    command
        .env_clear()
        .env("HOME", root)
        .env("PATH", root)
        .env("FLEET_LOCAL_HOST", "fixture-local")
        .env("PLANGRAPH_FLEET_OPS", root.join("ops"))
        .env("PLANGRAPH_SPAWN_STATE", root.join("spawn-state"))
        .env("PLANGRAPH_PROC_ROOT", root.join("proc"))
        .current_dir(root)
        .args(["-c", startup, "fixture"])
        .arg(root.join("pg-spawnd"));
    command
}

/// Run the ordinary launcher after a ready handover and replacement of the original.
pub(super) fn ordinary_respawn(first: Output, root: &Path) -> Output {
    assert!(first.status.success(), "{first:?}");
    fs::write(root.join("handoff.md"), "replacement original").unwrap();
    let saved: Value = serde_json::from_slice(
        &fs::read(root.join(".local/state/routing/launch/build.json")).unwrap(),
    )
    .unwrap();
    fs::write(
        root.join("first-handoff"),
        saved["handoff"].as_str().unwrap(),
    )
    .unwrap();
    command(root, false)
        .args(["session", "build"])
        .arg(root)
        .args([
            "fixture",
            "medium",
            saved["prompt_file"].as_str().unwrap(),
            "--respawn",
        ])
        .output()
        .unwrap()
}

pub(super) fn numbered_resume(first: Output, root: &Path) -> Output {
    assert!(first.status.success(), "{first:?}");
    let launch = root.join(".local/state/routing/launch");
    let mut saved: Value =
        serde_json::from_slice(&fs::read(launch.join("build.json")).unwrap()).unwrap();
    let pair = root.join("writer-pair");
    fs::create_dir(&pair).unwrap();
    let card = pair.join("handoff.card.md");
    let handoff = pair.join("handoff.md");
    fs::write(&card, "# writer card · writer-0003 · 2026-01-01T00:00Z\n").unwrap();
    fs::write(&handoff, "verified writer handoff\n").unwrap();
    saved["name"] = json!("writer");
    saved["session_name"] = json!("writer-0003");
    saved["card"] = json!(card);
    saved["handoff"] = json!(handoff);
    fs::write(launch.join("sessions/writer-0003.json"), saved.to_string()).unwrap();
    command(root, false)
        .args(["session", "writer-0003"])
        .arg(root)
        .args([
            "fixture",
            "medium",
            saved["prompt_file"].as_str().unwrap(),
            "--respawn",
        ])
        .output()
        .unwrap()
}

/// The session ID reported by the launcher, including otherwise eligible baseline IDs.
pub(super) fn reported_successor<'a>(
    case: &str,
    next: &'a str,
    peer: &'a str,
    unrelated: &'a str,
) -> &'a str {
    match case {
        "baseline-successor" => peer,
        "parent-baseline"
        | "unrelated-successor"
        | "identity-reservation-observed"
        | "identity-reservation-failed-setup"
        | "identity-retry-observed" => unrelated,
        _ => next,
    }
}

/// Vary one roster identity or state field while keeping the checkout and launch time.
pub(super) fn decorate_started(case: &str, row: &mut Value) {
    match case {
        "identity-bare-role" => row["name"] = json!("build"),
        "identity-distinct-job" | "numbered-record-collision" | "two-handoffs" => {
            row["jobId"] = json!("abcd1234")
        }
        "identity-failed-row" => row["state"] = json!("failed"),
        _ => {}
    }
}

/// Timestamp the marker after the replacement fixture PID has a prior process-start tick.
pub(super) fn ready_time(case: &str) -> SystemTime {
    if case == "retry-union" {
        // The replacement is the fixture's own PID. Its start tick must precede the marker.
        // SAFETY: sysconf reads the tick frequency and does not take a pointer.
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        assert!(ticks > 0);
        std::thread::sleep(std::time::Duration::from_secs_f64(2.0 / ticks as f64));
    }
    SystemTime::now()
}

/// Give the first incarnation a process that can verifiably exit before child admission.
pub(super) fn set_previous_process(case: &str, root: &Path, row: &mut Value) {
    if case != "retry-union" {
        return;
    }
    let mut peer = Command::new("/bin/sleep").arg("15").spawn().unwrap();
    fs::write(root.join("peer-resumed.json"), row.to_string()).unwrap();
    fs::write(root.join("peer-pid"), format!("{}\n", peer.id())).unwrap();
    row["pid"] = json!(peer.id());
    let exited = root.join("peer-exited");
    std::thread::spawn(move || {
        peer.wait().unwrap();
        let _ = fs::write(exited, "");
    });
}

/// Set up an isolated child boundary or a roster larger than Linux's single-argument limit.
pub(super) fn prepare(case: &str, root: &Path, exe: &Path) {
    if matches!(
        case,
        "parent-vanished" | "identity-reservation-observed" | "identity-reservation-failed-setup"
    ) {
        fs::hard_link(exe, root.join("pg-spawnd-real")).unwrap();
        pg_worker_core::executable_test_support::write_executable(
            root.join("launch-child"),
            "#!/bin/sh\n: > child-entered\nexec ./pg-spawnd-real \"$@\"\n",
        );
    }
    if case == "large-binding" {
        let rows = (0..4000)
            .map(|index| {
                json!({"sessionId":format!("eeeeeeee-eeee-eeee-eeee-{index:012x}"),"name":"other"})
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join(",");
        fs::write(root.join("history.json"), rows).unwrap();
    }
}

pub(super) fn prepare_review_case(case: &str, root: &Path, next: &str, outgoing: &str) {
    let write = |path: &str, value: Value| fs::write(root.join(path), value.to_string()).unwrap();
    if case == "digest-daemon" {
        fs::hard_link(std::env::current_exe().unwrap(), root.join("digest-driver")).unwrap();
        pg_worker_core::executable_test_support::write_executable(
            root.join("plangraph"),
            r#"#!/bin/sh
if [ "$1" = resume-digest ]; then
  FIXTURE_RUN_DIGEST=1 exec ./digest-driver --exact ready::handover::daemon_prompt_digest_uses_the_predecessor_without_client_environment --nocapture
fi
"#,
        );
        let records = root.join(".local/state/routing/launch/sessions");
        fs::create_dir_all(&records).unwrap();
        for (name, id) in [("build-0002", outgoing), ("build-0008", "decoy")] {
            fs::write(
                records.join(format!("{name}.json")),
                json!({"session_name":name,"session_id":id}).to_string(),
            )
            .unwrap();
        }
        let queued = json!({"type":"queue-operation","operation":"enqueue",
            "timestamp":"2026-02-01T00:00:00Z",
            "content":"<cross-session-message from=\"fixture\">queued for the verified predecessor</cross-session-message>"});
        let log = root.join(format!(".claude/projects/work/{outgoing}.jsonl"));
        fs::write(log, format!("{queued}\n")).unwrap();
        let mut late = queued;
        late["content"] = json!("<cross-session-message from=\"fixture\">late order during predecessor shutdown</cross-session-message>");
        fs::write(root.join("daemon-late-order"), format!("{late}\n")).unwrap();
        write(
            ".claude/projects/work/decoy.jsonl",
            json!({"type":"assistant",
            "message":{"id":"decoy-turn","content":[{"type":"text","text":"decoy turn"}]}}),
        );
    }
    if matches!(
        case,
        "linked-stale-answer" | "linked-wrong-session" | "linked-old-same-session"
    ) {
        let linked = root.join("predecessor-transcript.jsonl");
        write(
            "linked-job.json",
            json!({"sessionId":next, "linkScanPath": linked}),
        );
        let transcript_session = if case == "linked-old-same-session" {
            next
        } else {
            outgoing
        };
        write(
            "predecessor-transcript.jsonl",
            json!({"type":"assistant","sessionId":transcript_session,
            "timestamp":"2000-01-01T00:00:00Z","message":{"content":"predecessor answer"}}),
        );
        write(
            "fresh-linked-job.json",
            json!({"sessionId":next, "linkScanPath": root.join("fresh-answer.jsonl")}),
        );
    }
    if matches!(case, "symlink-originals" | "symlink-originals-changed") {
        let path = root.join("marker.json");
        let mut marker: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        marker["handoff_snapshot"] = json!("missing.md");
        marker["card_snapshot"] = json!("missing.card.md");
        fs::write(path, marker.to_string()).unwrap();
        for (source, target) in [
            ("handoff.md", "target.md"),
            ("handoff.card.md", "target.card.md"),
        ] {
            fs::rename(root.join(source), root.join(target)).unwrap();
            std::os::unix::fs::symlink(target, root.join(source)).unwrap();
        }
    }
}

/// A second ready uses a different pair and the saved prompt recovered by the first ready.
pub(super) fn digest_worker(case: &str, root: &Path, row: &mut Value, id: &str) {
    if case != "digest-daemon" {
        return;
    }
    let mut worker = Command::new("/bin/sleep")
        .arg("60")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = worker.id();
    row["pid"] = json!(pid);
    row["id"] = json!("11111111");
    fs::create_dir_all(root.join(".claude/daemon")).unwrap();
    fs::write(
        root.join(".claude/daemon/roster.json"),
        json!({"workers":{"11111111":{"pid":pid,"sessionId":id}}}).to_string(),
    )
    .unwrap();
    fs::write(root.join("daemon-worker"), format!("{pid}\n")).unwrap();
    let exited = root.join("daemon-worker-exited");
    std::thread::spawn(move || {
        worker.wait().unwrap();
        let _ = fs::write(exited, "");
    });
}

pub(super) fn second_handover(
    mut command: Command,
    first: Output,
    root: &Path,
    mut marker: Value,
    next: &str,
) -> Output {
    use sha2::{Digest, Sha256};
    assert!(first.status.success(), "{first:?}");
    let role = root.join(".local/state/routing/launch/build.json");
    let saved: Value = serde_json::from_slice(&fs::read(role).unwrap()).unwrap();
    assert_eq!(saved["prompt_file"], saved["handoff"]);
    assert_eq!(
        fs::read_to_string(saved["prompt_file"].as_str().unwrap()).unwrap(),
        "checked"
    );
    assert!(!root.join("handoff.md").exists());
    let handoff = "next handoff";
    let card = "# build card · build-0003 · 2026-01-01T00:00Z\n";
    fs::write(root.join("second.md"), handoff).unwrap();
    fs::write(root.join("second.card.md"), card).unwrap();
    marker["session_id"] = json!(next);
    marker["ts"] = json!(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64());
    marker["handoff"] = json!("second.md");
    marker["card"] = json!("second.card.md");
    marker["handoff_snapshot"] = Value::Null;
    marker["card_snapshot"] = Value::Null;
    marker["handoff_sha256"] = json!(format!("{:x}", Sha256::digest(handoff)));
    marker["card_sha256"] = json!(format!("{:x}", Sha256::digest(card)));
    fs::write(root.join("marker.json"), marker.to_string()).unwrap();
    command.output().unwrap()
}
