#![cfg(unix)]

use rusqlite::Connection;
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

#[path = "../../test_support/python.rs"]
mod test_python;

/// Export original observations through the real adapter and import both resets in one hour.
#[test]
fn throughput_quota_history_preserves_source_fields() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let source = root.join("quota.sqlite3");
    let published = root.join("quota.json");
    let db = Connection::open(&source).unwrap();
    db.execute_batch(
        "CREATE TABLE quota_snapshots(id INTEGER PRIMARY KEY, provider, connection_id, window_key,
            remaining_percentage, is_exhausted, next_reset_at, created_at);
        INSERT INTO quota_snapshots VALUES
            (1,'codex','sample','daily',20,1,'2026-11-21T11:30:00Z','2026-11-21T11:15:00.125Z'),
            (2,'codex','sample','daily',90,0,'2026-11-22T11:30:00Z','2026-11-21T11:35:00Z');",
    )
    .unwrap();
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut export = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    export
        .current_dir(root)
        .env("HOME", root)
        .env_remove("PLANGRAPH_ENV_FILE")
        .env("PLANGRAPH_PYTHON", test_python::command().get_program())
        .env("QUOTA_SNAPSHOT_DB", &source)
        .env("PLANGRAPH_THROUGHPUT_QUOTA", &published)
        .args(["throughput", "export-quota"])
        .arg(checkout);
    let result: Value = serde_json::from_str(&output(&mut export)).unwrap();
    assert_eq!(result["rows"], 2);
    let original = fs::read(&published).unwrap();
    let rows: Value = serde_json::from_slice(&original).unwrap();
    assert_eq!(rows[0]["source_kind"], "snapshot_db");
    assert_eq!(rows[0]["schema_version"], 1);
    assert_eq!(rows[0]["remaining_percentage"], 20);
    assert_eq!(rows[0]["is_exhausted"], 1);

    let landing = root.join("landing.sqlite3");
    Connection::open(&landing)
        .unwrap()
        .execute_batch(
            "CREATE TABLE landing(repo, landed_sha, train, parts, build_started_at,
             landed_at, PRIMARY KEY(repo,landed_sha));",
        )
        .unwrap();
    let snapshot = root.join("keeper.json");
    fs::write(&snapshot, r#"{"items":[]}"#).unwrap();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["commit", "--allow-empty", "-qm", "base"]);
    let cli = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command
            .current_dir(root)
            .env("HOME", root)
            .env_remove("PLANGRAPH_ENV_FILE")
            .env_remove("PLANGRAPH_THROUGHPUT_RUNS")
            .env("PLANGRAPH_LANDING_DB", &landing)
            .env("PLANGRAPH_THROUGHPUT_QUOTA", &published)
            .arg("throughput");
        command
    };
    let collect = [
        "collect",
        "fixture/repo",
        "fixture",
        "HEAD",
        "keeper.json",
        "2026-11-21T11:00:00Z",
        "2026-11-21T12:00:00Z",
    ];
    let mut without_range = rows.clone();
    without_range[0]["publication_first_ns"] = Value::Null;
    without_range[0]["publication_last_ns"] = Value::Null;
    fs::write(&published, serde_json::to_vec(&without_range).unwrap()).unwrap();
    output(cli().args(collect));
    let mut management = rows.as_array().unwrap().clone();
    management.extend([
        json!({"provider":"codex","connectionId":"other","windowKey":"weekly",
            "timestamp":"1795261680.125","remainingPct":42,"HOLD_S":1800}),
        json!({"provider":"codex","windowKey":"daily","createdAt":"2026-11-21T11:58:00Z",
            "remainingPercentage":60,"nextResetAt":"2026-11-22T11:30:00Z"}),
    ]);
    fs::write(&published, serde_json::to_vec(&management).unwrap()).unwrap();
    output(cli().args(collect));
    let report: Value =
        serde_json::from_str(&output(cli().args(["report", "fixture/repo"]))).unwrap();
    let samples = report["quota_samples"].as_array().unwrap();
    assert_eq!(samples.len(), 4, "{samples:?}");
    assert_eq!(samples[0]["reset_at"], "2026-11-21T11:30:00Z");
    assert_eq!(samples[0]["observed_at"], "2026-11-21T11:15:00.125Z");
    assert_eq!(samples[0]["remaining_percent"], 20.0);
    assert_eq!(samples[0]["exhausted"], true);
    assert_eq!(
        samples[0]["publication_first_ns"],
        rows[0]["publication_first_ns"]
    );
    assert_eq!(
        samples[0]["publication_last_ns"],
        rows[0]["publication_last_ns"]
    );
    assert_eq!(samples[1]["reset_at"], "2026-11-22T11:30:00Z");
    assert_eq!(samples[2]["unpaired_reason"], "reset_unobserved");
    assert_eq!(samples[3]["unpaired_reason"], "account_unverified");
    assert_eq!(
        report["quota_comparison"]["scope"],
        "account-level estimate only"
    );
    assert!(report["quota_comparison"]["campaign_percentage_points_per_item"].is_null());

    db.execute("DELETE FROM quota_snapshots", []).unwrap();
    output(&mut export);
    assert_eq!(fs::read(&published).unwrap(), b"[]\n");
    let alias = root.join("source-link");
    std::os::unix::fs::symlink(&source, &alias).unwrap();
    let same_source = export
        .env("PLANGRAPH_THROUGHPUT_QUOTA", &alias)
        .output()
        .unwrap();
    assert!(!same_source.status.success());
    assert!(alias.is_symlink());
    let blocked_destination = root.join("blocked-export");
    fs::create_dir(&blocked_destination).unwrap();
    let previous = blocked_destination.join("previous.json");
    fs::write(&previous, b"prior bytes").unwrap();
    let unwritable = export
        .env("PLANGRAPH_THROUGHPUT_QUOTA", &blocked_destination)
        .output()
        .unwrap();
    assert!(!unwritable.status.success());
    assert!(String::from_utf8_lossy(&unwritable.stderr).contains("cannot publish quota history"));
    assert_eq!(fs::read(previous).unwrap(), b"prior bytes");

    db.execute("DROP TABLE quota_snapshots", []).unwrap();
    let unreadable = export
        .env("PLANGRAPH_THROUGHPUT_QUOTA", &published)
        .output()
        .unwrap();
    assert!(!unreadable.status.success());
    assert!(String::from_utf8_lossy(&unreadable.stderr).contains("adapter returned failure"));
    assert_eq!(fs::read(&published).unwrap(), b"[]\n");
}

fn output(command: &mut Command) -> String {
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

fn git(repo: &Path, args: &[&str]) -> String {
    output(git_command(repo).args(args))
}

fn git_command(repo: &Path) -> Command {
    let mut command = Command::new("git");
    pg_worker_core::host_command::isolate_git(&mut command);
    command
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "commit.gpgsign=false"]);
    command
}

#[test]
fn throughput_persists_both_baseline_days_in_landing_database() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let git_path = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("git"))
        .find(|path| path.is_file())
        .expect("git on PATH");
    std::os::unix::fs::symlink(git_path.canonicalize().unwrap(), bin.join("git")).unwrap();
    git(root.path(), &["init", "-q", "-b", "main"]);
    for date in [
        "2026-11-19T12:00:00Z",
        "2026-11-20T12:00:00Z",
        "2026-11-21T12:00:00Z",
    ] {
        output(
            git_command(root.path())
                .env("GIT_AUTHOR_DATE", date)
                .env("GIT_COMMITTER_DATE", date)
                .args([
                    "commit",
                    "--quiet",
                    "--allow-empty",
                    "-m",
                    date,
                    "-m",
                    "Plan-Item: fixture:SHARED",
                ]),
        );
    }
    let day20 = git(root.path(), &["rev-parse", "HEAD^"]);
    let day19 = git(root.path(), &["rev-parse", "HEAD^^"]);
    let day21 = git(root.path(), &["rev-parse", "HEAD"]);
    let db = root.path().join("landing.sqlite3");
    let connection = Connection::open(&db).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE landing(repo TEXT,landed_sha TEXT,train TEXT,parts TEXT,
         build_started_at TEXT,landed_at TEXT,PRIMARY KEY(repo,landed_sha));",
        )
        .unwrap();
    connection.execute(
        "INSERT INTO landing VALUES('fixture/repo',?1,'fixture','[1,2]','2026-11-21T11:00:00Z','2026-11-21T12:00:00Z')",
        [day21.trim()],
    ).unwrap();
    let snapshot = root.path().join("keeper.json");
    fs::write(&snapshot, json!({"items":[
        {"project":"fixture","key":"fixture:A","state":"done","done_at":"2026-11-20T15:00:00Z"},
        {"project":"fixture","key":"fixture:B","state":"done","done_at":"2026-11-21T16:00:00Z"},
        {"project":"different","key":"different:A","state":"done","done_at":"2026-11-21T16:00:00Z"}
    ]}).to_string()).unwrap();
    let runs = root.path().join("runs");
    let writer = runs.join("run-writer");
    fs::create_dir_all(&writer).unwrap();
    fs::write(
        writer.join("record.json"),
        json!({
            "run_id":"run-writer","run_kind":"native-codex","host":"fixture","status":"completed",
            "started":"2026-11-21T10:00:00Z","ended":"2026-11-21T12:00:00Z",
            "final_head":day21.trim(),
            "review":{"verdict":"ACCEPT","head":day21.trim(),"accepted_at":"2026-11-21T11:45:00Z"},
            "writer_turns":[{"started":"2026-11-21T10:00:00Z","ended":"2026-11-21T11:00:00Z"}]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        writer.join("ledger.jsonl"),
        "{\"model\":\"fixture-model\",\"tokens\":1200}\n",
    )
    .unwrap();
    let quota = root.path().join("quota.json");
    fs::write(
        &quota,
        json!([{
            "provider":"fixture","connection_id":"sample","window_key":"daily",
            "created_at":"2026-11-21T11:00:00Z","remaining_percentage":70,
            "next_reset_at":"2026-11-22T00:00:00Z"
        },{
            "provider":"fixture:other","window_key":"weekly",
            "created_at":"2026-11-21T11:30:00Z","remaining_percentage":40
        }])
        .to_string(),
    )
    .unwrap();
    let cli = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command
            .current_dir(root.path())
            .env("HOME", root.path())
            .env("PATH", &bin)
            .env_remove("PLANGRAPH_ENV_FILE")
            .env("PLANGRAPH_LANDING_DB", &db)
            .env("PLANGRAPH_THROUGHPUT_RUNS", &runs)
            .env("PLANGRAPH_THROUGHPUT_QUOTA", &quota);
        command
    };
    let collect = [
        "throughput",
        "collect",
        "fixture/repo",
        "fixture",
        "HEAD",
        snapshot.to_str().unwrap(),
        "2026-11-20T00:00:00Z",
        "2026-11-22T00:00:00Z",
    ];
    output(cli().args(collect));
    output(cli().args(collect));
    let mut shorter = collect;
    shorter[7] = "2026-11-21T17:30:00Z";
    output(cli().args(shorter));
    let report =
        output(
            cli()
                .env("PATH", root.path())
                .args(["throughput", "report", "fixture/repo"]),
        );
    let report: Value = serde_json::from_str(&report).unwrap();
    let days = report["days"].as_array().unwrap();
    assert_eq!(days.len(), 2, "{report}");
    let hand = git(
        root.path(),
        &[
            "rev-list",
            "--count",
            &format!("{}..{}", day19.trim(), day20.trim()),
        ],
    );
    assert_eq!(days[0]["commits"], hand.trim().parse::<u64>().unwrap());
    assert_eq!(days[0]["items_closed"], 1);
    assert_eq!(days[1]["items_closed"], 1);
    assert_eq!(days[0]["items_landed"], 1);
    assert_eq!(days[1]["items_landed"], 0);
    assert_eq!(days[1]["observed_seconds"], 86400);
    assert_eq!(days[1]["trains"], 1);
    assert_eq!(days[1]["train_parts"], 2);
    assert_eq!(days[1]["train_seconds"], 3600);
    assert_eq!(days[1]["accept_to_main_seconds"], 900.0);
    assert_eq!(report["writers"][1]["writer_active_share"], 0.5);
    assert_eq!(report["models"][0]["tokens_per_landed_commit"], 1200.0);
    let quota = report["quota"].as_array().unwrap();
    let row = |account: &str| quota.iter().find(|r| r["account"] == account).unwrap();
    assert_eq!(row("sample")["quota_headroom_percent"], 70.0);
    assert_eq!(row("sample")["window"], "daily");
    assert_eq!(row("sample")["reset_at"], "2026-11-22T00:00:00Z");
    assert_eq!(row("other")["quota_headroom_percent"], 40.0);
    assert!(
        row("other")["reset_at"].is_null(),
        "an unnamed reset stays unknown"
    );
    let rows: (i64, i64) = connection
        .query_row(
            "SELECT (SELECT COUNT(*) FROM throughput_hourly), (SELECT COUNT(*) FROM landing)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(rows, (48, 1));
    assert!(days[0]["accept_to_main_seconds"].is_null());
    let train = &report["trains"][0];
    for field in ["attempts", "ci_reruns", "drops", "fix_tasks"] {
        assert!(
            train[field].is_null(),
            "{field} is unknown without its lander column: {train}"
        );
    }
    assert_eq!(train["minutes_per_merged_batch"], 30.0, "{train}");
    let hours = report["hours"].as_array().unwrap();
    assert_eq!(hours.len(), 48);
    let landed = hours
        .iter()
        .find(|h| h["hour"] == "2026-11-20T12:00:00Z")
        .unwrap();
    assert_eq!(
        landed["items_landed"], 1,
        "the item landed in its hour: {report}"
    );
    let noon = hours
        .iter()
        .find(|h| h["hour"] == "2026-11-21T12:00:00Z")
        .unwrap();
    assert_eq!(
        noon["batches_merged"], 2,
        "two parts of the fixture train: {report}"
    );
}

#[test]
fn throughput_report_does_not_create_a_missing_landing_database() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("missing.sqlite3");
    let result = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .env("HOME", root.path())
        .env("PATH", root.path())
        .env_remove("PLANGRAPH_ENV_FILE")
        .env("PLANGRAPH_LANDING_DB", &db)
        .args(["throughput", "report", "fixture/repo"])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("landing database unavailable"));
    assert!(!db.exists());
}
