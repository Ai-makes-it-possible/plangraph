#[cfg(test)]
#[path = "../../test_support/python.rs"]
mod test_python;

use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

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

/// `plangraph quota ...` with an isolated home; `write` turns the per-host switch on.
fn quota_in(home: &Path, write: bool, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .current_dir(home)
        .env("HOME", home)
        .env("PLANGRAPH_ENV_FILE", home.join("none.env"))
        .env_remove("PLANGRAPH_NATIVE_QUOTA_WRITE")
        .arg("quota")
        .args(args);
    if write {
        command.env("PLANGRAPH_NATIVE_QUOTA_WRITE", "1");
    }
    command.output().unwrap()
}

/// One session record with a Codex rate limit and text that must never leave the file.
fn event(at: &str, limit: &str, used: &str) -> String {
    format!(
        "{{\"timestamp\":\"{at}\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"token\":\"SECRET-TOKEN\"}},\"message\":\"SECRET-PROMPT\",\"rate_limits\":{{\"limit_id\":\"{limit}\",\"plan_type\":\"SECRET-PLAN\",\"primary\":{{\"used_percent\":{used},\"window_minutes\":10080,\"resets_at\":1900000000}}}}}}}}\n"
    )
}

/// Write a session file below the home, creating its directories.
fn session(home: &Path, name: &str, text: &str) {
    let path = home.join(".codex/sessions").join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The rows a command printed.
fn rows(output: &Output) -> serde_json::Value {
    serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()["rows"].clone()
}

/// Both streams of a command as one text.
fn streams(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn native_quota_x1_projects_newest_event_only() {
    let home = tempfile::tempdir().unwrap();
    // The flat file sorts first and holds the newer of two events within one second.
    session(
        home.path(),
        "a-rollout.jsonl",
        &(event("2026-01-01T10:00:00.900Z", "codex", "25")
            + &event("2026-01-01T11:00:00Z", "codex_other", "99")),
    );
    session(
        home.path(),
        "2026/01/01/z-rollout.jsonl",
        &event("2026-01-01T10:00:00.100Z", "codex", "80"),
    );
    let out = quota_in(
        home.path(),
        false,
        &["native-observe", "--account", "writer-a"],
    );
    assert!(out.status.success(), "{}", streams(&out));
    assert_eq!(
        rows(&out),
        serde_json::json!([{"provider":"codex","connection_id":"writer-a","window_key":"weekly",
            "remaining_percentage":75.0,"next_reset_at":1_900_000_000,
            "created_at":"2026-01-01T10:00:00.900Z"}])
    );
    assert!(!streams(&out).contains("SECRET"), "{}", streams(&out));
    // A session directory moved to another disk is still read.
    #[cfg(unix)]
    {
        let root = home.path().join(".codex/sessions");
        std::fs::rename(&root, home.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(home.path().join("moved"), &root).unwrap();
        let linked = quota_in(home.path(), false, &["native-observe"]);
        assert_eq!(rows(&linked)[0]["remaining_percentage"], 75.0);
    }
    // Without a binding the report omits the account and says so.
    let unbound = quota_in(home.path(), false, &["native-observe"]);
    assert_eq!(rows(&unbound)[0].get("connection_id"), None);
    assert!(streams(&unbound).contains("no account binding"));
}

#[test]
fn native_quota_x2_reports_unusable_sessions() {
    let good = event("2026-01-01T10:00:00Z", "codex", "25");
    let observe = |text: Option<&str>| {
        let home = tempfile::tempdir().unwrap();
        if let Some(text) = text {
            session(home.path(), "rollout.jsonl", text);
        }
        let out = quota_in(home.path(), false, &["native-observe", "--account", "a"]);
        assert!(!streams(&out).contains("SECRET"), "{}", streams(&out));
        (rows(&out), streams(&out), out.status.success())
    };
    let newest_bad = good.clone() + &event("2026-01-01T11:00:00Z", "codex", "101");
    let conflict = good.clone() + &event("2026-01-01T10:00:00Z", "codex", "26");
    let future = event("2999-01-01T00:00:00Z", "codex", "25");
    let undated = good.clone() + &event("SECRET-TIME", "codex", "25");
    let wrong_type = good.clone()
        + r#"{"timestamp":"2026-01-01T11:00:00Z","payload":{"rate_limits":{"limit_id":"codex","primary":"SECRET"}}}"#
        + "\n";
    for (text, reason) in [
        (None, "no_session_source"),
        (Some(""), "no_codex_observation"),
        (Some("{\"rate_limits\" SECRET\n"), "malformed_record"),
        (Some(newest_bad.as_str()), "invalid_reading"),
        (Some(wrong_type.as_str()), "invalid_reading"),
        (Some(conflict.as_str()), "ambiguous_observation"),
        (Some(future.as_str()), "future_observation"),
        (Some(undated.as_str()), "invalid_timestamp"),
    ] {
        let (rows, text, success) = observe(text);
        assert_eq!(rows, serde_json::json!([]), "{reason}");
        assert!(!success && text.contains(reason), "{reason}: {text}");
    }
    // A trailing partial record does not supersede the last complete one.
    let partial = good.clone() + event("2026-01-01T11:00:00Z", "codex", "90").trim_end();
    assert_eq!(observe(Some(&partial)).0[0]["remaining_percentage"], 75.0);
    // Identical copies at one instant are one observation.
    assert_eq!(
        observe(Some(&(good.clone() + &good))).0[0]["remaining_percentage"],
        75.0
    );
}

#[test]
fn native_quota_x4_gates_writes_and_preserves_publication() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    session(
        dir,
        "rollout.jsonl",
        &event("2026-01-01T10:00:00Z", "codex", "25"),
    );
    let (artifact, envelope, out) = (
        dir.join("a.json"),
        dir.join("db.json"),
        dir.join("published.json"),
    );
    let path = |p: &Path| p.to_str().unwrap().to_owned();
    let observe = |write: bool| {
        quota_in(
            dir,
            write,
            &[
                "native-observe",
                "--account",
                "a",
                "--out",
                &path(&artifact),
            ],
        )
    };
    let native = format!("a={}", path(&artifact));
    let merge = |write: bool| {
        quota_in(
            dir,
            write,
            &[
                "native-merge",
                "--envelope",
                &path(&envelope),
                "--native",
                &native,
                "--out",
                &path(&out),
            ],
        )
    };
    std::fs::write(&envelope, r#"{"observed_at":1767261600,"rows":[]}"#).unwrap();
    assert!(observe(false).status.success());
    assert!(!artifact.exists(), "report-only wrote the artifact");
    assert!(observe(true).status.success());
    let report = merge(false);
    assert_eq!(rows(&report)[0]["connection_id"], "a");
    assert!(!out.exists(), "report-only published");
    assert!(merge(true).status.success(), "{}", streams(&merge(true)));
    let published = std::fs::read(&out).unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&published).unwrap();
    assert_eq!(doc["observed_at"], 1_767_261_600);
    assert_eq!(doc["rows"].as_array().unwrap().len(), 1);
    assert!(merge(true).status.success());
    assert_eq!(
        std::fs::read(&out).unwrap(),
        published,
        "a retry changed it"
    );
    // An invalid base envelope keeps the previous publication.
    std::fs::write(&envelope, "{").unwrap();
    assert!(!merge(true).status.success());
    assert_eq!(std::fs::read(&out).unwrap(), published);
    // A contribution with a foreign field or account never enters the envelope.
    std::fs::write(&envelope, r#"{"observed_at":1767261600,"rows":[]}"#).unwrap();
    let mut bad: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&artifact).unwrap()).unwrap();
    bad["rows"][0]["connection_id"] = "other".into();
    std::fs::write(&artifact, bad.to_string()).unwrap();
    let rejected = merge(true);
    assert!(
        streams(&rejected).contains("invalid"),
        "{}",
        streams(&rejected)
    );
    let doc: serde_json::Value = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
    assert_eq!(doc["rows"], serde_json::json!([]));
    // Without an account binding the switched-on run refuses and leaves the artifact as it was.
    let earlier = std::fs::read(&artifact).unwrap();
    let unbound = quota_in(dir, true, &["native-observe", "--out", &path(&artifact)]);
    assert!(!unbound.status.success(), "{}", streams(&unbound));
    assert_eq!(std::fs::read(&artifact).unwrap(), earlier);
    // A failed scan leaves no earlier row behind for delivery.
    std::fs::remove_dir_all(dir.join(".codex")).unwrap();
    assert!(!observe(true).status.success());
    let empty: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&artifact).unwrap()).unwrap();
    assert_eq!(empty, serde_json::json!({"rows":[]}));
}

#[cfg(unix)]
#[test]
fn quota_export_and_push_publish_the_store_and_the_switched_on_native_rows() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let db = dir.join("quota.sqlite");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE quota_snapshots (id INTEGER PRIMARY KEY, provider, connection_id,
               window_key, remaining_percentage, is_exhausted, next_reset_at, created_at);
             INSERT INTO quota_snapshots VALUES
               (1, 'codex', 'db', 'weekly', 90, 0, NULL, '2026-01-01T10:00:00Z');",
        )
        .unwrap();
    let artifact = dir.join("a.json");
    std::fs::write(
        &artifact,
        r#"{"rows":[{"provider":"codex","connection_id":"a","window_key":"weekly","remaining_percentage":75.0,"next_reset_at":1900000000,"created_at":"2026-01-01T11:00:00Z"}]}"#,
    )
    .unwrap();
    let worker = dir.join("worker");
    let sent = dir.join("ssh.args");
    pg_worker_core::executable_test_support::write_private_executable(
        dir.join("ssh"),
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nfor last; do :; done\nHOME='{}' exec sh -c \"$last\"\n",
            sent.display(),
            worker.display()
        ),
    );
    let path = std::env::join_paths(
        std::iter::once(dir.to_path_buf())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let publish = |write: bool, verb: &str, target: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .env("PLANGRAPH_ENV_FILE", dir.join("none.env"))
            .env("QUOTA_SNAPSHOT_DB", &db)
            .env("PATH", &path)
            .env_remove("PLANGRAPH_NATIVE_QUOTA_WRITE")
            .args(["quota", verb, target, "--native"])
            .arg(format!("a={}", artifact.display()));
        if write {
            command.env("PLANGRAPH_NATIVE_QUOTA_WRITE", "1");
        }
        let out = command.output().unwrap();
        assert!(out.status.success(), "{}", streams(&out));
        streams(&out)
    };
    let accounts = |file: &Path| {
        let doc: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        assert!(doc["observed_at"].as_i64().unwrap() > 1_767_225_600);
        doc["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["connection_id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let export = dir.join("export.json");
    let report = publish(false, "--export", export.to_str().unwrap());
    assert!(report.contains("report only"), "{report}");
    assert_eq!(accounts(&export), ["db"]);
    publish(true, "--push", "worker-a");
    let sent = std::fs::read_to_string(&sent).unwrap();
    assert!(sent.lines().any(|arg| arg == "worker-a"), "{sent}");
    assert_eq!(
        accounts(&worker.join(".config/plangraph/quota-facts.json")),
        ["db", "a"]
    );
}

#[cfg(unix)]
#[test]
fn quota_export_gives_up_on_a_store_adapter_that_hangs() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = dir.path().join("python");
    pg_worker_core::executable_test_support::write_private_executable(
        &adapter,
        "#!/bin/sh\nexec sleep 60\n",
    );
    let began = Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(dir.path())
        .env("PLANGRAPH_ENV_FILE", dir.path().join("none.env"))
        .env("PLANGRAPH_PYTHON", &adapter)
        .args(["quota", "--export"])
        .arg(dir.path().join("out.json"))
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", streams(&out));
    assert!(
        began.elapsed() < Duration::from_secs(50),
        "{}",
        streams(&out)
    );
}

/// A stand-in `claude` that prints one usage report and records that it was asked.
#[cfg(unix)]
fn fake_claude(dir: &Path, result: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("claude-fake");
    let body = serde_json::json!({"is_error":false,"result":result}).to_string();
    std::fs::write(
        &script,
        format!("#!/bin/sh\necho x >> \"$0.calls\"\ncat <<'EOF'\n{body}\nEOF\n"),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

#[cfg(unix)]
#[test]
fn native_quota_claude_reads_only_the_current_lines_and_asks_at_most_every_ten_minutes() {
    let home = tempfile::tempdir().unwrap();
    let report = "SECRET-SESSIONS 48 sessions\nCurrent week (all models): 8% used \u{b7} resets Jan 7, 2999, 11am (UTC)\nSECRET-TAIL";
    let script = fake_claude(home.path(), report);
    let artifact = home.path().join("claude-rows.json");
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .current_dir(home.path())
            .env("HOME", home.path())
            .env("PLANGRAPH_ENV_FILE", home.path().join("none.env"))
            .env("PLANGRAPH_NATIVE_QUOTA_WRITE", "1")
            .env("PLANGRAPH_CLAUDE_BIN", &script)
            .args([
                "quota",
                "native-observe",
                "--provider",
                "claude",
                "--account",
                "seat-a",
                "--out",
            ])
            .arg(&artifact)
            .output()
            .unwrap()
    };
    let first = run();
    assert!(first.status.success(), "{}", streams(&first));
    let row = &rows(&first)[0];
    assert_eq!(row["provider"], "claude");
    assert_eq!(row["window_key"], "weekly");
    assert_eq!(row["remaining_percentage"], 92.0);
    assert!(!streams(&first).contains("SECRET"), "{}", streams(&first));
    assert!(!std::fs::read_to_string(&artifact)
        .unwrap()
        .contains("SECRET"));
    let second = run();
    assert!(second.status.success(), "{}", streams(&second));
    let calls = std::fs::read_to_string(home.path().join("claude-fake.calls")).unwrap();
    assert_eq!(
        calls.lines().count(),
        1,
        "the second pass must reuse the artifact"
    );
}
