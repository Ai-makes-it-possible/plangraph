use super::fixture::{Queue, PROJECT, REPO};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, process::Command};

const CURRENT: &str = "Fixture/Repo";

/// Drive the host-sync environment family and the production hourly tick through a forge redirect.
#[test]
fn telemetry_repository_rename_repairs_settings_and_moves_rows_once() {
    let queue = Queue::new();
    let forge = queue.path("forge.json");
    fs::write(
        &forge,
        fs::read_to_string(&forge).unwrap().replace(REPO, CURRENT),
    )
    .unwrap();
    let former = "former/repo";
    let scope = queue.path(".");
    let config = scope.join(".config/plangraph");
    let checkout = scope.join("code/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(checkout.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&scope, &checkout).unwrap();
    let git = pg_worker_core::git_test_support::command(&scope)
        .args([
            "remote",
            "add",
            "origin",
            "https://github.com/fIXTURE/rEPO.git",
        ])
        .output()
        .unwrap();
    assert!(git.status.success(), "{git:?}");
    let original = format!("PLANGRAPH_THROUGHPUT_REPO={former}\r\n# keep this\r\nPLANGRAPH_THROUGHPUT_PROJECT=owner-choice\r\n");
    let file = config.join("throughput.env");
    fs::write(&file, &original).unwrap();
    let run = |command: &mut Command| {
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        output.stdout
    };
    let before: Value = serde_json::from_slice(&run(queue.cli().args([
        "collect",
        former,
        PROJECT,
        "main",
        "keeper.json",
        "2026-11-21T11:00:00Z",
        "2026-11-21T12:00:00Z",
    ])))
    .unwrap();
    assert_eq!(before["sources"]["forge_lookup"]["state"], "unreadable");
    assert_eq!(before["forge_lookup_reasons"], json!(["renamed"]));
    let db = queue.db();
    let count = |sql| db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
    assert_eq!(
        count("SELECT count(*) FROM throughput_landing_membership"),
        0
    );
    db.execute_batch(
        "INSERT INTO landing VALUES ('Former/Repo','old','moved','[{}]','2026-11-21T11:40:00Z','2026-11-21T11:45:00Z'),
             ('FORMER/Repo','duplicate','loses','[]',NULL,NULL),
             ('fixture/repo','duplicate','kept','[]',NULL,NULL),
             ('unrelated/repo','other','untouched','[]',NULL,NULL),
             ('earlier/repo','duplicate','earlier','[]',NULL,NULL);
         CREATE TABLE weekly_five_numbers(repo TEXT,week_until TEXT,report TEXT,PRIMARY KEY(repo,week_until));
         INSERT INTO weekly_five_numbers VALUES ('Former/Repo','2026-11-23','{}');",
    ).unwrap();
    let envelope = json!({"repo":"Former/Repo","landed_sha":"old","landed_at":1795261500,"part_count":2,"parts":[{"pr":21,"items":[]},{"pr":22,"items":[]}]});
    db.execute(
        "INSERT INTO throughput_landing_membership VALUES('Former/Repo','old',1795261500,'fixture-digest',?1)",
        [envelope.to_string()],
    ).unwrap();
    let before: Value = serde_json::from_slice(&run(queue.cli().args(["report", former]))).unwrap();
    assert!(before["trains"]
        .as_array()
        .unwrap()
        .iter()
        .any(|train| train["landed_sha"] == "old"));
    let quota = scope.join(".omniroute");
    fs::create_dir(&quota).unwrap();
    rusqlite::Connection::open(quota.join("storage.sqlite")).unwrap().execute_batch(
        "CREATE TABLE quota_snapshots(id,provider,connection_id,window_key,remaining_percentage,is_exhausted,next_reset_at,created_at);"
    ).unwrap();
    let install = |family| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_host-sync"));
        command
            .current_dir(&scope)
            .env("HOME", &scope)
            .env_remove("QUOTA_SNAPSHOT_DB")
            .env_remove("OMNIROUTE_DATA_DIR")
            .env_remove("QUOTA_GATEWAY_CONTAINER")
            .env(
                "PATH",
                std::env::join_paths(
                    std::iter::once(scope.join("bin"))
                        .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
                )
                .unwrap(),
            )
            .args(["--install-env", family]);
        command.output().unwrap()
    };
    let correct_forge = fs::read(&forge).unwrap();
    fs::write(
        &forge,
        r#"{"data":{"repository":{"nameWithOwner":"unrelated/repo"}}}"#,
    )
    .unwrap();
    let refused = install("five-numbers");
    assert!(!refused.status.success(), "{refused:?}");
    assert!(String::from_utf8_lossy(&refused.stdout)
        .contains("origin-mismatch-without-verified-redirect"));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("PLANGRAPH_THROUGHPUT_REPO"));
    assert!(fs::read_to_string(&file).unwrap().starts_with(&original));
    fs::write(&forge, correct_forge).unwrap();
    let repaired = install("throughput");
    assert!(repaired.status.success(), "{repaired:?}");
    assert!(String::from_utf8_lossy(&repaired.stdout).contains("repaired-rename"));
    let refreshed = install("five-numbers");
    assert!(refreshed.status.success(), "{refreshed:?}");
    let settings = fs::read_to_string(&file).unwrap();
    assert!(settings.starts_with("PLANGRAPH_THROUGHPUT_REPO=\"fIXTURE/rEPO\"\r\n# keep this\r\nPLANGRAPH_THROUGHPUT_PROJECT=owner-choice\r\n"));
    assert!(settings.contains("PLANGRAPH_THROUGHPUT_FORMER_REPO=\"former/repo\""));
    assert!(settings.contains("PLANGRAPH_THROUGHPUT_RUNS="));
    assert!(settings.contains("PLANGRAPH_THROUGHPUT_SNAPSHOT="));
    assert!(settings.contains("QUOTA_SNAPSHOT_DB="));
    assert!(settings.contains("PLANGRAPH_THROUGHPUT_QUOTA="));
    let weekly = config.join("five-numbers.env");
    let evidence = fs::read_to_string(&weekly).unwrap();
    assert!(evidence.contains("PLANGRAPH_WEEKLY_EVIDENCE_DIR="));
    fs::remove_file(quota.join("storage.sqlite")).unwrap();
    let repeated = install("five-numbers");
    assert!(repeated.status.success(), "{repeated:?}");
    assert_eq!(fs::read_to_string(file).unwrap(), settings);
    assert_eq!(fs::read_to_string(weekly).unwrap(), evidence);
    fs::write(
        config.join("plangraph.env"),
        "# fixture bootstrap settings\n",
    )
    .unwrap();
    let manifest = plangraph_cli::deploy_manifest::Manifest::parse(include_str!(
        "../../../../deploy/manifest.toml"
    ))
    .unwrap();
    let units = manifest.units_for(&["keeper".into()].into_iter().collect());
    for (name, family) in [
        ("pg-throughput", "throughput"),
        ("pg-five-numbers", "five-numbers"),
    ] {
        let entry = units.iter().find(|entry| entry.name == name).unwrap();
        assert_eq!(entry.env_family.as_deref(), Some(family));
        assert!(entry
            .env_files
            .iter()
            .all(|name| config.join(name).is_file()));
    }

    let tick = |repo| {
        serde_json::from_slice::<Value>(&run(queue
            .cli()
            .env(
                "PLANGRAPH_THROUGHPUT_FORMER_REPO",
                " , former/repo , earlier/repo ",
            )
            .args(["tick", repo, PROJECT, "main", "keeper.json"])))
        .unwrap()
    };
    let state = scope.join(".local/state/plangraph");
    fs::create_dir_all(&state).unwrap();
    let journal = state.join("rollout-restore.json");
    fs::write(&journal, "{}").unwrap();
    assert_eq!(
        tick(CURRENT)["deferred"],
        "release rollback journal is active"
    );
    assert_eq!(
        count("SELECT count(*) FROM landing WHERE repo COLLATE NOCASE='former/repo'"),
        2
    );
    fs::File::open(&journal)
        .unwrap()
        .set_times(
            fs::FileTimes::new()
                .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7200)),
        )
        .unwrap();
    let stale = queue
        .cli()
        .args(["tick", CURRENT, PROJECT, "main", "keeper.json"])
        .output()
        .unwrap();
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("journal remains active"));
    fs::remove_file(&journal).unwrap();
    let stale_settings = queue
        .cli()
        .env("PLANGRAPH_THROUGHPUT_REPO", former)
        .env("PLANGRAPH_THROUGHPUT_FORMER_REPO", "earlier/repo")
        .args(["tick", former, PROJECT, "main", "keeper.json"])
        .output()
        .unwrap();
    assert!(!stale_settings.status.success());
    assert!(String::from_utf8_lossy(&stale_settings.stderr).contains("settings changed"));
    let moved = tick(CURRENT);
    assert_eq!(
        moved["repository_moves"][0]["tables"]["landing"],
        json!({"moved":1,"collisions":1})
    );
    assert_ne!(
        moved["repository_moves"][0]["backup"],
        moved["repository_moves"][1]["backup"]
    );
    let backup =
        rusqlite::Connection::open(moved["repository_moves"][0]["backup"].as_str().unwrap())
            .unwrap();
    assert_eq!(
        backup
            .query_row(
                "SELECT count(*) FROM landing WHERE repo COLLATE NOCASE='former/repo'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    assert_eq!(
        count("SELECT count(*) FROM throughput_pr_time WHERE repo='Fixture/Repo'"),
        2
    );
    assert_eq!(
        count("SELECT count(*) FROM throughput_landing_membership WHERE repo='Fixture/Repo'"),
        3
    );
    let (bytes, digest): (String, String) = db.query_row(
        "SELECT envelope,digest FROM throughput_landing_membership WHERE repo='Fixture/Repo' AND landed_sha='old'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    let stored: Value = serde_json::from_str(&bytes).unwrap();
    assert_eq!(stored["repo"], CURRENT);
    assert_eq!(stored["parts"], envelope["parts"]);
    assert_eq!(digest, format!("{:x}", Sha256::digest(bytes.as_bytes())));
    assert_eq!(
        count("SELECT count(*) FROM weekly_five_numbers WHERE repo='Fixture/Repo'"),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM landing WHERE repo='unrelated/repo' OR train='kept'"),
        2
    );
    assert!(tick(REPO).get("repository_moves").is_none());
    assert_eq!(count("SELECT count(*) FROM throughput_pr_time"), 2);
    assert_eq!(
        count("SELECT count(*) FROM throughput_hourly WHERE repo='Fixture/Repo' AND bucket=(SELECT MIN(bucket) FROM throughput_hourly)"),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM landing WHERE repo COLLATE NOCASE='fixture/repo'"),
        2
    );

    let report: Value =
        serde_json::from_slice(&run(queue.cli().args(["report", CURRENT]))).unwrap();
    assert!(report["trains"]
        .as_array()
        .unwrap()
        .iter()
        .any(|train| train["landed_sha"] == "old"));

    fs::write(
        queue.path("forge.json"),
        json!({"data":{"repository":{"nameWithOwner":"unrelated/repo"}}}).to_string(),
    )
    .unwrap();
    let rejected = queue
        .cli()
        .env("PLANGRAPH_THROUGHPUT_FORMER_REPO", "unrelated/repo")
        .args(["tick", CURRENT, PROJECT, "main", "keeper.json"])
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("does not have a verified redirect"));
    assert_eq!(
        count("SELECT count(*) FROM landing WHERE repo='unrelated/repo'"),
        1
    );
}

#[path = "../../../test_support/python.rs"]
mod test_python;

/// The hourly tick exports fresh quota data, then reports a failed refresh without reusing it.
#[test]
fn telemetry_tick_exports_quota_and_reports_failed_refresh() {
    let queue = Queue::new();
    let checkout = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::os::unix::fs::symlink(checkout.join("src"), queue.path("src")).unwrap();
    let snapshot = queue.path("quota.sqlite3");
    let published = queue.path("quota.json");
    rusqlite::Connection::open(&snapshot).unwrap().execute_batch(
        "CREATE TABLE quota_snapshots(id INTEGER PRIMARY KEY, provider, connection_id, window_key,
             remaining_percentage, is_exhausted, next_reset_at, created_at);
         INSERT INTO quota_snapshots VALUES
             (1,'codex','sample','daily',20,1,'2026-11-21T11:30:00Z','2026-11-21T11:15:00Z');",
    ).unwrap();
    let tick = |destination: Option<&std::path::Path>| {
        let mut command = queue.cli();
        command
            .env("QUOTA_SNAPSHOT_DB", &snapshot)
            .env("PLANGRAPH_PYTHON", test_python::command().get_program());
        if let Some(destination) = destination {
            command.env("PLANGRAPH_THROUGHPUT_QUOTA", destination);
        }
        let output = command
            .args(["tick", REPO, PROJECT, "main", "keeper.json"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let result = tick(Some(&published));
    assert!(result["quota_export_error"].is_null(), "{result}");
    let bytes = fs::read(&published).unwrap();
    let rows: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(rows[0]["source_kind"], "snapshot_db");
    assert_eq!(rows[0]["remaining_percentage"], 20);
    fs::remove_file(&snapshot).unwrap();
    let result = tick(Some(&published));
    assert_eq!(
        result["quota_export_error"],
        "quota snapshot database unavailable"
    );
    assert_eq!(result["sources"]["quota"]["state"], "unreadable");
    assert_eq!(fs::read(&published).unwrap(), bytes);
    assert_eq!(tick(None)["sources"]["quota"]["state"], "not_set");
}

/// The collector gives a full pending batch its first forge request before any new arrivals.
#[test]
fn telemetry_collect_queries_retries_before_arrivals() {
    let queue = Queue::new();
    let db = queue.db();
    db.execute_batch(
        "CREATE TABLE throughput_landing_membership_gap(
            repo,landed_sha,observed_at,reason,PRIMARY KEY(repo,landed_sha));",
    )
    .unwrap();
    let git = |args: &[&str]| {
        let result = pg_worker_core::git_test_support::command(&queue.path("."))
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    };
    let tree = git(&["rev-parse", "HEAD^{tree}"]);
    let missing = "ffffffffffffffffffffffffffffffffffffffff";
    db.execute("INSERT INTO throughput_landing_membership_gap VALUES (?1,?2,-1,'queue_association_unavailable')", rusqlite::params![REPO, missing]).unwrap();
    let mut pending = Vec::new();
    for index in 0..25 {
        let sha = git(&[
            "commit-tree",
            &tree,
            "-p",
            &queue.base,
            "-m",
            &format!("pending {index}"),
        ]);
        db.execute(
            "INSERT INTO throughput_landing_membership_gap VALUES(?1,?2,?3,'queue_association_unavailable')",
            rusqlite::params![REPO, sha, index],
        ).unwrap();
        pending.push(sha);
    }
    pg_worker_core::executable_test_support::write_executable(
        queue.path("bin/gh"),
        "#!/bin/sh\ncat >> requests\nprintf '\\n' >> requests\ncat forge.json\n",
    );
    queue.collect();
    let requests = fs::read_to_string(queue.path("requests")).unwrap();
    let first = requests.lines().next().unwrap();
    assert!(pending.iter().all(|sha| first.contains(sha)));
    assert!(!first.contains(&queue.merge));
    assert!(!requests.contains(missing));
    assert!(
        db.query_row(
            "SELECT attempted FROM throughput_landing_lookup_attempt WHERE landed_sha=?1",
            [missing],
            |row| row.get::<_, i64>(0)
        )
        .unwrap()
            > 0
    );
    assert!(requests
        .lines()
        .skip(1)
        .any(|query| query.contains(&queue.merge)));
}
