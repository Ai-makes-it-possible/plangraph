use super::fixture::{Queue, PROJECT, REPO};

use serde_json::{json, Value};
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
            "https://github.com/Fixture/Repo.git",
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
        "INSERT INTO landing VALUES ('former/repo','old','moved','[{}]','2026-11-21T11:40:00Z','2026-11-21T11:45:00Z'),
             ('former/repo','duplicate','loses','[]',NULL,NULL),
             ('fixture/repo','duplicate','kept','[]',NULL,NULL),
             ('unrelated/repo','other','untouched','[]',NULL,NULL);
         CREATE TABLE weekly_five_numbers(repo TEXT,week_until TEXT,report TEXT,PRIMARY KEY(repo,week_until));
         INSERT INTO weekly_five_numbers VALUES ('former/repo','2026-11-23','{}');",
    ).unwrap();
    let quota = scope.join(".omniroute");
    fs::create_dir(&quota).unwrap();
    rusqlite::Connection::open(quota.join("storage.sqlite")).unwrap().execute_batch(
        "CREATE TABLE quota_snapshots(id,provider,connection_id,window_key,remaining_percentage,is_exhausted,next_reset_at,created_at);"
    ).unwrap();
    let install = || {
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
            .args(["--install-env", "five-numbers"]);
        run(&mut command)
    };
    install();
    let settings = fs::read_to_string(&file).unwrap();
    assert!(settings.starts_with("PLANGRAPH_THROUGHPUT_REPO=\"Fixture/Repo\"\r\n# keep this\r\nPLANGRAPH_THROUGHPUT_PROJECT=owner-choice\r\n"));
    assert!(settings.contains("PLANGRAPH_THROUGHPUT_FORMER_REPO=\"former/repo\""));
    assert!(settings.contains("PLANGRAPH_THROUGHPUT_RUNS="));
    assert!(settings.contains("PLANGRAPH_THROUGHPUT_SNAPSHOT="));
    assert!(settings.contains("QUOTA_SNAPSHOT_DB="));
    assert!(settings.contains("PLANGRAPH_THROUGHPUT_QUOTA="));
    let weekly = config.join("five-numbers.env");
    let evidence = fs::read_to_string(&weekly).unwrap();
    assert!(evidence.contains("PLANGRAPH_WEEKLY_EVIDENCE_DIR="));
    install();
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
    for entry in manifest
        .units_for(&["keeper".into()].into_iter().collect())
        .into_iter()
        .filter(|unit| matches!(unit.name.as_str(), "pg-throughput" | "pg-five-numbers"))
    {
        assert!(entry.env_family.is_some());
        assert!(entry
            .env_files
            .iter()
            .all(|name| config.join(name).is_file()));
    }

    let tick = || {
        serde_json::from_slice::<Value>(&run(queue
            .cli()
            .env("PLANGRAPH_THROUGHPUT_FORMER_REPO", former)
            .args(["tick", CURRENT, PROJECT, "main", "keeper.json"])))
        .unwrap()
    };
    let moved = tick();
    assert_eq!(
        moved["repository_moves"][0]["tables"]["landing"],
        json!({"moved":1,"collisions":1})
    );
    let backup =
        rusqlite::Connection::open(moved["repository_moves"][0]["backup"].as_str().unwrap())
            .unwrap();
    assert_eq!(
        backup
            .query_row(
                "SELECT count(*) FROM landing WHERE repo='former/repo'",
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
        2
    );
    assert_eq!(
        count("SELECT count(*) FROM weekly_five_numbers WHERE repo='Fixture/Repo'"),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM landing WHERE repo='unrelated/repo' OR train='kept'"),
        2
    );
    assert!(tick().get("repository_moves").is_none());
    assert_eq!(
        count("SELECT count(*) FROM landing WHERE repo='fixture/repo'"),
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
    assert_eq!(
        count("SELECT count(*) FROM landing WHERE repo='unrelated/repo'"),
        1
    );
}
