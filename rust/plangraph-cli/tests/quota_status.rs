#[cfg(test)]
#[path = "../../test_support/python.rs"]
mod test_python;

use std::path::Path;
use std::process::{Command, Output};

fn quota_status(db: &Path) -> Output {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(repo)
        .env("PLANGRAPH_ENV_FILE", db.with_extension("env"))
        .args(["quota", "--db"])
        .arg(db)
        .output()
        .unwrap()
}

#[test]
fn quota_status_reports_latest_usage_per_provider_account_and_window() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("quota #1.sqlite");
    let fixture = test_python::command()
        .args([
            "-c",
            r#"
import sqlite3, sys
with sqlite3.connect(sys.argv[1]) as db:
    db.executescript('''
        CREATE TABLE quota_snapshots (id INTEGER PRIMARY KEY, provider, connection_id,
          window_key, remaining_percentage, is_exhausted, next_reset_at, created_at);
        INSERT INTO quota_snapshots VALUES
          (1, 'codex', 'a', 'weekly', 90, 0, NULL, '2026-11-21T10:00:00Z'),
          (2, 'codex', 'a', 'weekly', 26.5, 0, NULL, '2026-11-21T11:00:00Z'),
          (3, 'agy', 'b', 'daily', 50, 1, NULL, '2026-11-21T11:00:00Z'),
          (4, 'codex', 'a', 'daily', NULL, 0, NULL, '2026-11-21T11:00:00Z'),
          (5, 'codex', 'b', 'daily', 99.9, 0, NULL, '2026-11-21T11:00:00Z');
    ''')
"#,
        ])
        .arg(&db)
        .status()
        .unwrap();
    assert!(fixture.success());
    let result = quota_status(&db);
    assert!(result.status.success(), "{:?}", result);
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(text.contains("agy\tb\tdaily\t100% / 100%"), "{text}");
    assert!(text.contains("codex\ta\tweekly\t73.5% / 100%"), "{text}");
    assert!(text.contains("codex\ta\tdaily\tunknown"), "{text}");
    assert!(text.contains("codex\tb\tdaily\t0.1% / 100%"), "{text}");
    assert!(!text.contains("10% / 100%"), "{text}");
}

#[test]
fn quota_status_leaves_an_unavailable_store_unknown_and_does_not_create_it() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("absent.sqlite");
    let result = quota_status(&db);
    assert!(result.status.success(), "{:?}", result);
    assert_eq!(String::from_utf8(result.stdout).unwrap(), "quota unknown\n");
    assert!(!db.exists());
}

#[test]
fn quota_status_keeps_an_empty_connection_id_apart_from_the_provider_suffix_account() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("quota.sqlite");
    let fixture = test_python::command()
        .args([
            "-c",
            r#"
import sqlite3, sys
with sqlite3.connect(sys.argv[1]) as db:
    db.executescript("""
        CREATE TABLE quota_snapshots (id INTEGER PRIMARY KEY, provider, connection_id,
          window_key, remaining_percentage, is_exhausted, next_reset_at, created_at);
        INSERT INTO quota_snapshots VALUES
          (1, 'codex:a', '', 'weekly', 80, 0, NULL, '2026-11-21T10:00:00Z'),
          (2, 'codex', 'a', 'weekly', 10, 0, NULL, '2026-11-21T11:00:00Z');
    """)
"#,
        ])
        .arg(&db)
        .status()
        .unwrap();
    assert!(fixture.success());
    let text = String::from_utf8(quota_status(&db).stdout).unwrap();
    // Two accounts as before: the unnamed one and `a`; the empty id is not merged into `a`.
    assert!(text.contains("codex\t\tweekly\t20% / 100%"), "{text}");
    assert!(text.contains("codex\ta\tweekly\t90% / 100%"), "{text}");
}

use serde_json::{json, Value};

/// Invoke the published quota dispatch with an isolated writer home.
fn native(home: &Path, subcommand: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .current_dir(home)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("PLANGRAPH_ENV_FILE", home.join("absent.env"))
        .args(["quota", subcommand]);
    command
}

/// Build only synthetic session events, including fields outside the quota contract.
fn rate_event(at: &str, limit: &str, used: Value) -> String {
    json!({
        "timestamp": at, "type": "event_msg", "session_id": "private-session-marker",
        "payload": {"type": "token_count", "prompt": "private-prompt-marker",
            "rate_limits": {"limit_id": limit, "primary": {
                "used_percent": used, "window_minutes": 300, "resets_at": 1600697723,
                "tokens": "private-token-marker"},
                "secondary": {"used_percent": 99}}}
    })
    .to_string()
        + "\n"
}

/// Run observation and decode the row array without allowing any fixture text to escape.
fn observation(home: &Path, args: &[&str]) -> (Output, Value) {
    let result = native(home, "native-observe").args(args).output().unwrap();
    for stream in [&result.stdout, &result.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains("private-"));
    }
    let rows = serde_json::from_slice(&result.stdout).unwrap_or_else(|_| panic!("{result:?}"));
    (result, rows)
}

/// Ranking follows the event instant across layouts down to fractional seconds.
#[test]
fn native_quota_x1_projects_newest_event_only() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let sessions = home.join(".codex/sessions");
    let shard = sessions.join("2020/09/21");
    std::fs::create_dir_all(&shard).unwrap();
    let event = |fraction, limit, used| rate_event(fraction, limit, json!(used));
    let earlier = event("2020-09-21T14:13:20.100Z", "codex", 15.0);
    let later = event("2020-09-21T14:13:20.200Z", "codex", 62.5);
    let unrelated = event("2020-09-21T14:13:20.900Z", "other", 25.0);
    std::fs::write(sessions.join("rollout-z.jsonl"), earlier.clone()).unwrap();
    std::fs::write(
        shard.join("rollout-a.jsonl"),
        later.clone() + &unrelated + &earlier,
    )
    .unwrap();
    std::fs::write(shard.join("rollout-copy.jsonl"), later).unwrap();
    #[cfg(unix)]
    {
        let ignored = home.join("outside.jsonl");
        std::fs::write(&ignored, "private-malformed-link\n").unwrap();
        std::os::unix::fs::symlink(ignored, sessions.join("linked.jsonl")).unwrap();
    }
    let (result, rows) = observation(home, &["--account", "bound-a"]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        rows,
        json!([{
            "provider":"codex", "connection_id":"bound-a", "window_key":"5h",
            "created_at":"2020-09-21T14:13:20.200Z", "remaining_percentage":37.5,
            "next_reset_at":1600697723
        }])
    );
}

/// An unusable newest record cannot fall back to older quota.
#[test]
fn native_quota_x2_reports_unusable_sessions() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let sessions = home.join(".codex/sessions");
    let file = sessions.join("rollout-a.jsonl");
    let report = |reason: &str| {
        let (result, rows) = observation(home, &[]);
        assert_eq!(rows, json!([]));
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(reason),
            "{result:?}"
        );
    };
    report("missing_sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    report("no_codex_event");
    std::fs::write(&file, "private-malformed\n").unwrap();
    report("malformed_session");
    let at = "2020-09-21T14:13:20.200Z";
    let valid = rate_event(at, "codex", json!(100));
    let invalid = rate_event("2020-09-21T14:13:20.300Z", "codex", json!(101));
    std::fs::write(&file, valid.clone() + &invalid).unwrap();
    report("invalid_primary");
    let wrong_shape = |stamp, shape| {
        let mut event: Value = serde_json::from_str(&rate_event(stamp, "codex", json!(0))).unwrap();
        event["payload"]["rate_limits"]["primary"] = shape;
        format!("{event}\n")
    };
    std::fs::write(
        &file,
        wrong_shape("2020-09-21T14:13:20.100Z", json!("bad shape")) + &valid,
    )
    .unwrap();
    assert_eq!(observation(home, &[]).1[0]["remaining_percentage"], 0.0);
    std::fs::write(
        &file,
        valid.clone() + &wrong_shape("2020-09-21T14:13:20.300Z", json!([0, 300, 1600697723])),
    )
    .unwrap();
    report("invalid_primary");
    std::fs::write(&file, valid.clone() + &rate_event(at, "codex", json!(10))).unwrap();
    report("ambiguous_observation");
    std::fs::write(
        &file,
        valid.clone() + &rate_event("bad", "codex", json!(10)),
    )
    .unwrap();
    report("invalid_timestamp");
    std::fs::write(
        &file,
        valid.clone() + &rate_event("2099-01-01T00:00:00Z", "codex", json!(10)),
    )
    .unwrap();
    report("future_observation");
    std::fs::write(&file, valid + invalid.trim_end()).unwrap();
    let (result, rows) = observation(home, &[]);
    assert_eq!(rows[0]["remaining_percentage"], 0.0);
    assert!(rows[0].get("connection_id").is_none());
    assert!(String::from_utf8_lossy(&result.stderr).contains("missing_account_binding"));
}

/// The explicit switches gate atomic artifacts and leave earlier bytes on failure.
#[test]
fn native_quota_x4_gates_writes_and_preserves_publication() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let sessions = home.join(".codex/sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let session = sessions.join("rollout-a.jsonl");
    std::fs::write(
        &session,
        rate_event("2020-09-21T14:13:20.200Z", "codex", json!(20)),
    )
    .unwrap();
    let artifact = home.join("private.json");
    let base = home.join("base.json");
    let output = home.join("output.json");
    std::fs::write(&artifact, "prior artifact").unwrap();
    std::fs::write(&output, "prior publication").unwrap();
    let artifact_arg = artifact.to_str().unwrap();
    let write = ["--account", "bound-a", "--write", artifact_arg];
    let (_, expected) = observation(home, &write[..2]);
    assert_eq!(
        std::fs::read_to_string(&artifact).unwrap(),
        "prior artifact"
    );
    assert!(!observation(home, &write[2..]).0.status.success());
    let (result, rows) = observation(home, &write);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(rows, expected);
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(&artifact).unwrap()).unwrap(),
        expected
    );
    let mut with_extra = expected.clone();
    with_extra[0]["private-prompt"] = json!("private-payload");
    std::fs::write(&artifact, with_extra.to_string()).unwrap();
    std::fs::write(&base, r#"{"observed_at":1600697600,"rows":[]}"#).unwrap();
    let merge = |input_alias: &str, destination: Option<&Path>| {
        let mut command = native(home, "native-merge");
        command
            .arg("--base")
            .arg(&base)
            .args(["--input", input_alias])
            .arg(&artifact);
        if let Some(destination) = destination {
            command.arg("--write").arg(destination);
        }
        command.output().unwrap()
    };
    let report = merge("bound-a", None);
    assert!(report.status.success(), "{report:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&report.stdout).unwrap()["rows"],
        expected
    );
    assert_eq!(
        std::fs::read_to_string(&output).unwrap(),
        "prior publication"
    );
    assert!(merge("bound-a", Some(&output)).status.success());
    let published = std::fs::read(&output).unwrap();
    assert_eq!(published, report.stdout);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&output).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(merge("bound-a", Some(&output)).status.success());
    assert_eq!(std::fs::read(&output).unwrap(), published);
    assert!(!merge("bound-a", Some(&home.join("absent/out")))
        .status
        .success());
    let rejected = merge("other-binding", None);
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("invalid_host_contribution"));
    assert_eq!(
        serde_json::from_slice::<Value>(&rejected.stdout).unwrap()["rows"],
        json!([])
    );
    std::fs::remove_file(session).unwrap();
    let (failed, rows) = observation(home, &write);
    assert!(!failed.status.success());
    assert_eq!(rows, json!([]));
    let omitted = native(home, "native-merge")
        .arg("--base")
        .arg(&base)
        .output()
        .unwrap();
    assert!(omitted.status.success(), "{omitted:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&omitted.stdout).unwrap()["rows"],
        json!([])
    );
    std::fs::write(&base, "malformed").unwrap();
    assert!(!merge("bound-a", Some(&output)).status.success());
    assert_eq!(std::fs::read(output).unwrap(), published);
}
