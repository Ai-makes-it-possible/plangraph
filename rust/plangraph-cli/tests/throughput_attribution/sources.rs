//! Every missing source is named while the others still give their rows.
use super::fixture::{Queue, PROJECT, REPO};
use serde_json::{json, Value};
use std::{fs, process::Command};

const WINDOW: [&str; 2] = ["2026-11-21T11:00:00Z", "2026-11-21T12:00:00Z"];

/// A timed native match can supply unscoped transcript tokens after an accepted landing proves ownership.
#[test]
fn collection_requires_a_landing_to_attribute_unresolved_native_tokens() {
    use pg_worker_core::resource_history::harness::{self, Inbox, Session, Tokens};
    let queue = Queue::new();
    let start = chrono::DateTime::parse_from_rfc3339(WINDOW[0])
        .unwrap()
        .timestamp();
    let session = Session {
        id: harness::session_tag("fixture writer"),
        started: Some(start - 100),
        last: Some(start - 20),
        ended: Some(start - 20),
        role: Some("implement".into()),
        model: Some("fixture-model".into()),
        tokens: Some(Tokens {
            total: 8,
            ..Tokens::default()
        }),
        ..Session::default()
    };
    Inbox::record(
        &queue.path(harness::INBOX),
        &[json!({
            "host":"fixture-node","readable":true,
            (harness::SOURCE):{"records":[session],"complete":true}
        })],
        start,
    )
    .unwrap();
    fs::create_dir_all(queue.path("runs/fixture")).unwrap();
    fs::write(
        queue.path("runs/fixture/record.json"),
        json!({
            "run_id":"fixture-run","run_kind":"native-codex","session_id":"fixture writer",
            "started":start-100,"ended":start-20,"host":"fixture-node",
            "final_head":queue.merge_head,
            "review":{"head":queue.merge_head,"verdict":"ACCEPT","accepted_at":start}
        })
        .to_string(),
    )
    .unwrap();
    let runs = [("PLANGRAPH_THROUGHPUT_RUNS", "runs")];
    let later = ["2026-11-21T12:00:00Z", "2026-11-21T13:00:00Z"];
    collect(&queue, later, &runs);
    assert_eq!(
        sum(&queue, "SELECT count(*) FROM throughput_harness_session"),
        0
    );
    collect(&queue, WINDOW, &runs);
    assert_eq!(
        sum(
            &queue,
            "SELECT coalesce(sum(tokens),0) FROM throughput_accept_part"
        ),
        8
    );
    assert_eq!(
        sum(&queue, "SELECT count(*) FROM throughput_harness_session"),
        1
    );
}

/// Run one collection with extra settings; it must succeed.
fn collect(queue: &Queue, window: [&str; 2], env: &[(&str, &str)]) -> Value {
    let mut command: Command = queue.cli();
    command
        .args(["collect", "fixture/repo", "fixture", "main", "keeper.json"])
        .args(window)
        .envs(env.iter().copied());
    let result = command.output().unwrap();
    assert!(result.status.success(), "{result:?}");
    serde_json::from_slice(&result.stdout).unwrap()
}

/// The sum of one column of the hourly rows.
fn sum(queue: &Queue, query: &str) -> i64 {
    queue.db().query_row(query, [], |row| row.get(0)).unwrap()
}

/// Keep the complete legacy hour when the tick moves two spellings of the former repository.
#[test]
fn repository_move_keeps_complete_hour_in_either_insert_order() {
    let partial = ("Former/Repo", 1800, 2, 1);
    let complete = ("former/repo", 3600, 4, 3);
    for rows in [[partial, complete], [complete, partial]] {
        let queue = Queue::new();
        let db = queue.db();
        // The released schema has a case-sensitive key. Seed a later watermark so the
        // tick collects new hours without rewriting the hour whose move we are checking.
        db.execute_batch(
            "CREATE TABLE throughput_hourly(
                repo TEXT NOT NULL, bucket INTEGER NOT NULL, through INTEGER NOT NULL,
                commits INTEGER NOT NULL, items_closed INTEGER NOT NULL, PRIMARY KEY(repo,bucket));",
        )
        .unwrap();
        db.execute(
            "INSERT INTO throughput_hourly VALUES (?1,3600,7200,0,0)",
            [REPO],
        )
        .unwrap();
        for (repo, through, commits, items_closed) in rows {
            db.execute(
                "INSERT INTO throughput_hourly VALUES (?1,0,?2,?3,?4)",
                rusqlite::params![repo, through, commits, items_closed],
            )
            .unwrap();
        }

        let tick = queue
            .cli()
            .env("PLANGRAPH_THROUGHPUT_FORMER_REPO", "former/repo")
            .args(["tick", REPO, PROJECT, "main", "keeper.json"])
            .output()
            .unwrap();
        assert!(tick.status.success(), "{tick:?}");

        let stored = db
            .prepare(
                "SELECT repo,through,commits,items_closed FROM throughput_hourly WHERE bucket=0",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(stored, [(REPO.to_owned(), 3600, 4, 3)], "{rows:?}");
    }
}

#[test]
fn unset_and_unreadable_sources_are_named_and_the_rest_still_gives_rows() {
    let queue = Queue::new();
    fs::remove_file(queue.path("keeper.json")).unwrap();
    let output = collect(&queue, WINDOW, &[]);
    let sources = &output["sources"];
    assert_eq!(sources["writer_records"], json!({"state":"not_set"}));
    assert_eq!(sources["quota"], json!({"state":"not_set"}));
    assert_eq!(sources["keeper_snapshot"], json!({"state":"unreadable"}));
    assert_eq!(sources["forge_lookup"], json!({"state":"ok"}));
    assert_eq!(sources["weekly_ci"], json!({"state":"not_set"}));
    assert!(sum(&queue, "SELECT SUM(commits) FROM throughput_hourly") > 0);
    assert_eq!(
        sum(&queue, "SELECT COUNT(*) FROM throughput_landing_membership"),
        2
    );
    // The hour has no item count; it is not a measured zero.
    assert_eq!(sum(&queue, "SELECT COUNT(*) FROM throughput_items_gap"), 1);
}

#[test]
fn a_later_snapshot_fills_the_hours_collected_without_one() {
    let queue = Queue::new();
    let item = json!({"project":"fixture","key":"fixture:DONE","state":"done",
        "done_at":"2026-11-21T11:05:00Z"});
    // A snapshot older than the window end cannot serve the tick.
    fs::write(
        queue.path("keeper.json"),
        json!({"generated":"2026-11-21T11:30:00Z","items":[item]}).to_string(),
    )
    .unwrap();
    let output = collect(&queue, WINDOW, &[]);
    assert_eq!(
        output["sources"]["keeper_snapshot"],
        json!({"state":"stale","last":"2026-11-21"})
    );
    queue.snapshot(json!([item]));
    let later = ["2026-11-21T20:00:00Z", "2026-11-21T21:00:00Z"];
    let output = collect(&queue, later, &[]);
    assert_eq!(output["sources"]["keeper_snapshot"], json!({"state":"ok"}));
    assert_eq!(sum(&queue, "SELECT COUNT(*) FROM throughput_items_gap"), 0);
    assert_eq!(
        sum(&queue, "SELECT SUM(items_closed) FROM throughput_hourly"),
        1
    );
    assert_eq!(
        sum(&queue, "SELECT SUM(items_closed) FROM throughput_daily"),
        1
    );
}

#[test]
fn empty_old_and_broken_record_and_quota_sources_never_fail_the_tick() {
    let queue = Queue::new();
    fs::create_dir(queue.path("runs")).unwrap();
    fs::write(queue.path("quota.json"), "[]").unwrap();
    let env = [
        ("PLANGRAPH_THROUGHPUT_RUNS", "runs"),
        ("PLANGRAPH_THROUGHPUT_QUOTA", "quota.json"),
    ];
    let state = |name: &str| collect(&queue, WINDOW, &env)["sources"][name].clone();
    assert_eq!(state("writer_records"), json!({"state":"empty"}));
    assert_eq!(state("quota"), json!({"state":"empty"}));

    fs::create_dir(queue.path("runs/old")).unwrap();
    fs::write(
        queue.path("runs/old/record.json"),
        json!({"run_id":"old","run_kind":"native-codex","started":"2026-11-18T10:00:00Z"})
            .to_string(),
    )
    .unwrap();
    fs::write(
        queue.path("quota.json"),
        r#"[{"created_at":"2026-11-20T00:00:00Z"}]"#,
    )
    .unwrap();
    assert_eq!(
        state("writer_records"),
        json!({"state":"stale","last":"2026-11-18"})
    );
    assert_eq!(state("quota"), json!({"state":"stale","last":"2026-11-20"}));

    fs::create_dir(queue.path("runs/broken")).unwrap();
    fs::write(queue.path("runs/broken/record.json"), "{").unwrap();
    fs::write(queue.path("quota.json"), "{").unwrap();
    assert_eq!(
        state("writer_records"),
        json!({"state":"stale","last":"2026-11-18"})
    );
    assert_eq!(
        sum(
            &queue,
            "SELECT run_errors FROM throughput_harness_diagnostics"
        ),
        1
    );
    assert_eq!(state("quota"), json!({"state":"unreadable"}));
    let missing = [("PLANGRAPH_THROUGHPUT_RUNS", "quota.json")];
    assert_eq!(
        collect(&queue, WINDOW, &missing)["sources"]["writer_records"]["state"],
        "unreadable"
    );
}

#[test]
fn a_tick_whose_lookups_all_fail_names_the_forge() {
    let queue = Queue::new();
    queue.disable_forge();
    let output = collect(&queue, WINDOW, &[]);
    assert_eq!(
        output["sources"]["forge_lookup"],
        json!({"state":"unreadable"})
    );
}

#[test]
fn a_later_snapshot_stores_the_release_of_an_hour_collected_without_one() {
    let queue = Queue::new();
    fs::remove_file(queue.path("keeper.json")).unwrap();
    collect(&queue, WINDOW, &[]);
    let receipt = json!({"kind":"deploy","verified":true,"epoch":1,"at":"2026-11-21T11:40:00Z",
        "ref":{"source":"host-sync","landings":[queue.merge],"hosts":{"one":queue.merge}}});
    queue.snapshot(
        json!([{"project":"fixture","key":"fixture:MERGE","epoch":1,"state":"done",
        "done_at":"2026-11-21T11:05:00Z","evidence":[receipt]}]),
    );
    collect(
        &queue,
        ["2026-11-21T20:00:00Z", "2026-11-21T21:00:00Z"],
        &[],
    );
    assert_eq!(
        sum(&queue, "SELECT COUNT(*) FROM throughput_live_receipt"),
        1
    );
}

/// The exported quota file's time forms: each one dates the source.
#[test]
fn every_quota_time_form_dates_the_quota_source() {
    let queue = Queue::new();
    let state = |rows: Value| {
        fs::write(queue.path("quota.json"), rows.to_string()).unwrap();
        let env = [("PLANGRAPH_THROUGHPUT_QUOTA", "quota.json")];
        collect(&queue, WINDOW, &env)["sources"]["quota"].clone()
    };
    for time in [
        json!("2026-11-20T00:00:00Z"),
        json!("2026-11-20 00:00:00"),
        json!("1795132800"),
        json!(1_795_132_800_u64),
        json!(1_795_132_800_000_u64),
    ] {
        assert_eq!(
            state(json!([{"created_at":time}])),
            json!({"state":"stale","last":"2026-11-20"}),
            "{time}"
        );
    }
    // Rows without a readable time are not taken for fresh ones.
    assert_eq!(
        state(json!([{"created_at":"soon"}])),
        json!({"state":"unreadable"})
    );
}

#[test]
fn a_missing_run_folder_and_undated_records_are_unreadable() {
    let queue = Queue::new();
    let state = |folder: &str| {
        let env = [("PLANGRAPH_THROUGHPUT_RUNS", folder)];
        collect(&queue, WINDOW, &env)["sources"]["writer_records"].clone()
    };
    assert_eq!(state("moved"), json!({"state":"unreadable"}));
    fs::create_dir_all(queue.path("runs/undated")).unwrap();
    fs::write(
        queue.path("runs/undated/record.json"),
        json!({"run_id":"undated","run_kind":"native-codex"}).to_string(),
    )
    .unwrap();
    assert_eq!(state("runs"), json!({"state":"unreadable"}));
}

#[test]
fn a_tick_reports_the_age_of_the_weekly_ci_measurement() {
    let queue = Queue::new();
    let state = || collect(&queue, WINDOW, &[])["sources"]["weekly_ci"].clone();
    queue
        .db()
        .execute_batch("CREATE TABLE weekly_five_numbers(repo TEXT, week_until TEXT)")
        .unwrap();
    assert_eq!(state(), json!({"state":"empty"}));
    queue
        .db()
        .execute_batch("INSERT INTO weekly_five_numbers VALUES('fixture/repo','2026-10-01')")
        .unwrap();
    assert_eq!(state(), json!({"state":"stale","last":"2026-10-01"}));
}

#[test]
fn an_empty_run_root_setting_is_unset_and_an_empty_place_in_the_list_is_skipped() {
    let queue = Queue::new();
    let state = |roots: &str| {
        let env = [("PLANGRAPH_THROUGHPUT_RUNS", roots)];
        collect(&queue, WINDOW, &env)["sources"]["writer_records"].clone()
    };
    assert_eq!(state(""), json!({"state":"not_set"}));
    assert_eq!(state(":"), json!({"state":"not_set"}));
    fs::create_dir(queue.path("runs")).unwrap();
    assert_eq!(state("runs:"), json!({"state":"empty"}));
    assert_eq!(state("::runs"), json!({"state":"empty"}));
}

#[path = "sources/sessions.rs"]
mod sessions;
