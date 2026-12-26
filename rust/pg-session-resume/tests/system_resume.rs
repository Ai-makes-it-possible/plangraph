#![cfg(target_os = "linux")]
//! The real host reads claim-bound runtime evidence under a private home and proc tree.

use pg_session_resume::host::Host;
use pg_session_resume::record::Record;
use pg_session_resume::system::{codex_rollouts, transcript_path, System};
use serde_json::json;
use std::fs::{self, File, FileTimes};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

const BOUNDARY: u64 = 100;

fn put(path: &Path, bytes: impl AsRef<[u8]>, seconds: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(seconds)))
        .unwrap();
}

fn resumed(home: &Path) -> Record {
    Record {
        path: home.join("record.json"),
        value: json!({
            "session_name":"fixture", "session_id":"handle", "agent":"claude",
            "ts":5, "run_id":"fixture-run", "lane":"lane-a", "cwd":home.join("alias"),
            "pid":91, "pid_start":18,
            "resume":{"round":1},
            "resume_receipts":{"1":{
                "claim":{"id":"fixture-claim","lane":"lane-a","round":1,"head":"fixture-head",
                    "cwd":home.join("physical"),"offset":0},
                "child":{"pid":91,"start":18},
                "launched_ns":BOUNDARY * 1_000_000_000,
                "acknowledged_at":BOUNDARY,"session_name":"fixture","handle":"handle",
                "launch_ts":5,"launch_run":"fixture-run","kind":"transcript"
            }}
        }),
    }
}

#[test]
fn resumed_host_uses_current_runtime_evidence() {
    // Environment belongs to this child test process so other tests cannot change its paths.
    let Some(home) = std::env::var_os("FIXTURE_RESUME_HOME").map(PathBuf::from) else {
        let dir = tempfile::tempdir().unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "resumed_host_uses_current_runtime_evidence"])
            .env("FIXTURE_RESUME_HOME", dir.path())
            .env("HOME", dir.path())
            .env("CLAUDE_CONFIG_DIR", dir.path().join("claude-fixture"))
            .env("CLAUDE_DAEMON_ROSTER", dir.path().join("roster.json"))
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
        return;
    };

    let host = System {
        proc_root: home.join("proc"),
        exit_wait_ms: 0,
        log_file: home.join("lifecycle.log"),
        log_failed: false,
    };
    let config = home.join("claude-fixture");
    let physical = home.join("physical");
    fs::create_dir(&physical).unwrap();
    symlink(&physical, home.join("alias")).unwrap();
    let physical = physical.canonicalize().unwrap();
    let transcript = transcript_path(&config, physical.to_str().unwrap(), "handle");
    let alias_transcript = transcript_path(&config, home.join("alias").to_str().unwrap(), "handle");
    let mut rec = resumed(&home);
    put(&alias_transcript, "alias", BOUNDARY - 1);
    assert_eq!(
        host.transcript_file(&rec).as_deref(),
        Some(alias_transcript.as_path())
    );
    put(&transcript, "physical", BOUNDARY);
    assert_eq!(
        host.transcript_file(&rec).as_deref(),
        Some(transcript.as_path())
    );
    assert_eq!(host.activity_ts(&rec), None);
    put(&transcript, "physical", BOUNDARY + 1);
    assert_eq!(host.activity_ts(&rec), Some(BOUNDARY + 1));

    let activity = home.join("activity");
    let marker = home.join("turn-end");
    rec.value["activity_path"] = json!(activity);
    rec.value["turn_end_path"] = json!(marker);
    put(&activity, "", BOUNDARY - 1);
    put(&marker, "", BOUNDARY);
    assert_eq!(host.turn_ended(&rec), Some(false));
    put(&marker, "", BOUNDARY + 2);
    assert_eq!(host.turn_ended(&rec), Some(false));
    put(&activity, "", BOUNDARY + 1);
    assert_eq!(host.turn_ended(&rec), Some(true));

    let roster = home.join("roster.json");
    let one = |pid, start, handle| json!({"pid":pid,"procStart":start,"sessionId":handle});
    for (pid, start) in [(70, 12), (71, 13), (72, 14)] {
        put(
            &host.proc_root.join(format!("{pid}/stat")),
            format!("{pid} (fixture process) R {} {start}", ["0"; 18].join(" ")),
            BOUNDARY + 1,
        );
    }
    let publish = |workers, time| put(&roster, json!({"workers":workers}).to_string(), time);
    let first = one(70, json!(12), "handle");
    let second = one(71, json!("13"), "handle");
    let other = one(72, json!(14), "different");
    let reused = one(71, json!("99"), "handle");
    assert_eq!(host.resumed_job_id(&rec), None);
    assert!(!host.claude_worker_gone(&rec));
    publish(
        json!({"job01":first,"job02":reused,"other":other}),
        BOUNDARY + 1,
    );
    assert_eq!(host.resumed_job_id(&rec).as_deref(), Some("job01"));
    assert!(!host.claude_worker_gone(&rec));
    publish(json!({"job02":second}), BOUNDARY + 1);
    assert_eq!(host.resumed_job_id(&rec).as_deref(), Some("job02"));
    publish(json!({"job01":first,"job02":second}), BOUNDARY + 1);
    assert_eq!(host.resumed_job_id(&rec), None);
    assert!(!host.claude_worker_gone(&rec));
    publish(json!({"job02":reused}), BOUNDARY);
    assert!(!host.claude_worker_gone(&rec));
    publish(json!({"job02":reused}), BOUNDARY + 1);
    assert!(host.claude_worker_gone(&rec));
    publish(
        json!({"unidentified":{"pid":70,"procStart":12}}),
        BOUNDARY + 1,
    );
    assert!(!host.claude_worker_gone(&rec));
    publish(json!({"job02":reused}), BOUNDARY + 1);
    put(
        &host.proc_root.join("91/stat"),
        format!("91 (owner) R {} 18", ["0"; 18].join(" ")),
        BOUNDARY + 1,
    );
    assert!(!host.claude_worker_gone(&rec));

    let rollouts = home.join(".codex/sessions/2026/01/01");
    let matching = rollouts.join("rollout-fixture-thread.jsonl");
    put(&matching, "", BOUNDARY + 1);
    put(
        &rollouts.join("rollout-fixture-notthread.jsonl"),
        "",
        BOUNDARY + 1,
    );
    put(&rollouts.join("unrelated-thread.jsonl"), "", BOUNDARY + 1);
    assert_eq!(
        codex_rollouts(&home, "thread").as_slice(),
        std::slice::from_ref(&matching)
    );
    rec.value["agent"] = json!("codex");
    rec.value["thread_id"] = json!("thread");
    assert_eq!(host.transcript_file(&rec), Some(matching));
}
