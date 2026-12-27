use super::*;
use crate::throughput::database::SCHEMA;
use serde_json::json;

/// Empty stores, readings for another repository and empty spans need distinct chart messages.
#[test]
fn telemetry_distinguishes_an_inactive_collector_from_an_empty_span() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("landing.db");
    let env = Env::from([("PLANGRAPH_LANDING_DB".into(), path.display().to_string())]);
    let read = || {
        read(
            home.path(),
            &env,
            "demo",
            2 * DAY..=3 * DAY,
            std::convert::identity,
            |_| Dimensions::default(),
        )
    };
    let inactive = "The collector is not running on the controller.";
    let other_repo = "The store has no readings for this repository.";
    assert_eq!(read().items.missing, inactive);
    let db = Connection::open(path).unwrap();
    db.execute_batch(SCHEMA).unwrap();
    assert_eq!(read().items.missing, inactive);
    db.execute(
        "INSERT INTO throughput_hourly VALUES ('other',86400,90000,2,3)",
        [],
    )
    .unwrap();
    for chart in read().into_list() {
        assert!(chart.series.is_empty());
        assert_eq!(chart.missing, other_repo);
    }
    db.execute(
        "INSERT INTO throughput_hourly VALUES ('demo',86400,90000,2,3)",
        [],
    )
    .unwrap();
    let items = read().items;
    assert_ne!(items.missing, inactive);
    assert_ne!(items.missing, other_repo);
    assert!(items.series.is_empty());
}

#[test]
fn telemetry_day_has_hand_counted_observations_and_an_empty_day_stays_absent() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(SCHEMA).unwrap();
    db.execute_batch("
        CREATE TABLE throughput_landing_membership(repo TEXT, landed_sha TEXT, landed_at INTEGER, digest TEXT, envelope TEXT);
        CREATE TABLE throughput_landing_membership_gap(repo TEXT, landed_sha TEXT, observed_at INTEGER, reason TEXT);
        CREATE TABLE weekly_five_numbers(repo TEXT, week_until TEXT, report TEXT);
        INSERT INTO throughput_hourly VALUES ('demo',86400,90000,2,3);
        INSERT INTO throughput_hourly VALUES ('demo',93600,97200,0,1);
        INSERT INTO throughput_landing_membership VALUES
          ('demo','a',86460,'a','{\"landed_at\":86460,\"parts\":[{\"pr\":7,\"head\":\"one\"}]}'),
          ('demo','b',86470,'b','{\"landed_at\":86470,\"parts\":[{\"pr\":9,\"head\":\"two\"}]}'),
          ('demo','c',86480,'c','{\"landed_at\":86480,\"parts\":[{\"pr\":7,\"head\":\"one\"}]}');
        INSERT INTO throughput_landing_membership_gap VALUES ('demo','missing',172800,'unknown');
        INSERT INTO throughput_hourly VALUES ('demo',172800,176400,1,0);
        INSERT INTO throughput_accept_part VALUES
          ('demo','one','a',86460,10,'gpt-6.2-sol',30,1,0),
          ('demo','two','b',86470,10,'gpt-6.2-sol',50,1,0),
          ('demo','three','z',86480,10,'gpt-6.2-sol',NULL,1,0);
        INSERT INTO weekly_five_numbers VALUES
          ('demo','1970-01-08','{\"since\":\"1970-01-01\",\"until\":\"1970-01-08\",\"metrics\":{\"cost_per_landed_item\":{\"ci_job_minutes\":19}}}');
    ").unwrap();
    let mut page = Charts::default();
    let landings = page.ledger(
        &db,
        "demo",
        0,
        8 * DAY,
        &Dimensions::default(),
        std::convert::identity,
    );
    let records = [
        json!({"run_kind":"native-codex","final_head":"one","review":{"verdict":"ACCEPT","head":"one"},"started":86400,"review_rounds":1,"reviews":[{"head":"one","verdict":"ACCEPT"}]}),
        json!({"run_kind":"native-codex","final_head":"two","review":{"verdict":"ACCEPT","head":"two"},"started":86410,"review_rounds":2,"reviews":[{"head":"older","verdict":"REQUEST_CHANGES"},{"head":"two","verdict":"ACCEPT"}]}),
    ];
    page.writers(&landings, records.iter(), |_| Dimensions::default());
    let Charts {
        merged,
        merge_time,
        items,
        duration,
        rounds,
        ci,
        tokens,
    } = page;
    let value = |chart: &Chart, at| {
        chart.series[0]
            .values
            .iter()
            .find(|point| point.at == at)
            .map(|point| point.value)
    };
    assert_eq!(value(&merged, DAY), Some(2.0)); // PR 7 and PR 9, with one duplicate.
    assert_eq!(value(&merged, 2 * DAY), None); // A landing gap does not become a zero.
    assert_eq!(value(&items, DAY), Some(4.0)); // Three closures plus one.
    assert_eq!(value(&items, 2 * DAY), Some(0.0)); // The collector measured zero.
    assert_eq!(value(&items, 3 * DAY), None); // No collected hour.
    assert_eq!(value(&duration, DAY), Some(60.0)); // 60 and 60 seconds, divided by two.
    assert_eq!(value(&rounds, DAY), Some(3.0)); // One plus two rounds.
    assert_eq!(value(&tokens, DAY), Some(80.0)); // 30 plus 50 known tokens, one missing head.
    assert_eq!(value(&ci, 0), Some(19.0)); // The actual stored weekly total.
    assert_eq!(ci.series[0].values[0].until, Some(7 * DAY));
    assert!(merge_time.series.is_empty()); // No old row and no review times stored.
    for chart in [merged, items, duration, rounds, ci, tokens] {
        assert_eq!(value(&chart, 4 * DAY), None);
    }
    assert!(Charts::default()
        .into_list()
        .iter()
        .all(|chart| chart.series.is_empty()));
}

/// Suppressed models share one daily aggregate while an approved catalog model keeps its series.
#[test]
fn hidden_usage_models_are_combined_before_chart_serialization() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(SCHEMA).unwrap();
    db.execute_batch(
        "
        INSERT INTO throughput_hourly VALUES ('demo',86400,90000,2,3);
        INSERT INTO throughput_accept_part VALUES
          ('demo','one','a',86460,10,'private-one',30,1,0),
          ('demo','two','b',86470,10,'private-two',50,1,0),
          ('demo','three','c',86480,10,'anthropic/claude-sonnet-5',20,1,0);
    ",
    )
    .unwrap();
    let mut page = Charts::default();
    page.read_usage(&db, "demo", DAY, 2 * DAY, |mut dimensions| {
        dimensions.model = dimensions
            .model
            .filter(|name| name == "anthropic/claude-sonnet-5");
        dimensions
    });
    let series = page.tokens.series;
    assert_eq!(series.len(), 2);
    assert_eq!(series[0].dimensions.model, None);
    assert_eq!(series[0].values[0].value, 80.0);
    assert_eq!(series[0].values[0].samples, 2);
    assert_eq!(
        series[1].dimensions.model.as_deref(),
        Some("anthropic/claude-sonnet-5")
    );
    assert_eq!(series[1].values[0].value, 20.0);
}

/// An old lander row and a queue lookup of one pull request give one value.
#[test]
fn telemetry_time_to_merge_counts_each_pull_request_once() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("
        CREATE TABLE landing(repo TEXT, landed_sha TEXT, parts TEXT, build_started_at TEXT, landed_at TEXT);
        CREATE TABLE throughput_pr_time(repo TEXT, pr INTEGER, landed_sha TEXT, opened INTEGER, ready INTEGER, merged INTEGER);
        CREATE TABLE throughput_landing_membership_gap(repo TEXT, landed_sha TEXT, observed_at INTEGER, reason TEXT);
        INSERT INTO landing VALUES('demo','a','[7,8]','1970-01-02T00:00:00Z','1970-01-02T00:10:00Z');
        INSERT INTO throughput_pr_time VALUES
          ('demo',7,'a',86400,86400,86460), ('demo',9,'b',86400,86500,86800),
          ('other',11,'c',86400,86400,86401);
        INSERT INTO throughput_landing_membership_gap VALUES
          ('demo','d',86900,'queue_association_unavailable'), ('demo','e',86900,'no_merged_pr');
    ").unwrap();
    let mut page = Charts::default();
    page.read_merge_time(&db, "demo", DAY, 2 * DAY, &Dimensions::default());
    let point = &page.merge_time.series[0].values[0];
    // Pull requests 7 and 8 from the old row, 600 seconds each, and 9 from ready to merged.
    assert_eq!((point.value, point.samples), (500.0, 3));
    assert_eq!(
        page.merge_time.reason.as_deref(),
        Some("1 landing in this span still waits for its pull request answer.")
    );
}

/// The collector's stored states reach the charts they feed, and only those.
#[test]
fn telemetry_charts_name_the_missing_source() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("landing.db");
    let env = Env::from([("PLANGRAPH_LANDING_DB".into(), path.display().to_string())]);
    let read = |now| {
        read(
            home.path(),
            &env,
            "demo",
            2 * DAY..=now,
            std::convert::identity,
            |_| Dimensions::default(),
        )
    };
    // A database that is named but not there is not an unset one.
    assert_eq!(
        read(3 * DAY).duration.reason.as_deref(),
        Some("Landing database: unreadable.")
    );
    let unset = super::read(
        home.path(),
        &Env::new(),
        "demo",
        2 * DAY..=3 * DAY,
        std::convert::identity,
        |_| Dimensions::default(),
    );
    assert_eq!(
        unset.duration.reason.as_deref(),
        Some("Collector: no source set.")
    );
    std::fs::write(&path, "no database").unwrap();
    assert_eq!(
        read(3 * DAY).duration.reason.as_deref(),
        Some("Landing database: unreadable.")
    );
    std::fs::remove_file(&path).unwrap();
    let db = Connection::open(path).unwrap();
    db.execute_batch(SCHEMA).unwrap();
    let checked = chrono::Utc::now().timestamp();
    let states = |rows: &[(&str, &str, Option<i64>)]| {
        crate::throughput::sources::tests_table(&db, "demo", checked, rows);
    };
    states(&[
        ("writer_records", "stale", Some(DAY)),
        ("keeper_snapshot", "not_set", None),
        ("forge_lookup", "ok", None),
        ("weekly_ci", "empty", None),
        ("harness_sessions", "unreadable", None),
    ]);
    let charts = read(3 * DAY);
    for chart in [&charts.duration, &charts.tokens] {
        let reason = chart.reason.as_deref().unwrap();
        assert!(reason.contains("Writer records: last record of 1970-01-02."));
        assert!(reason.contains("Harness sessions: unreadable."));
    }
    assert_eq!(
        charts.rounds.reason.as_deref(),
        Some("Writer records: last record of 1970-01-02.")
    );
    assert_eq!(
        charts.items.reason.as_deref(),
        Some("Keeper snapshot: no source set.")
    );
    assert_eq!(
        charts.ci.reason.as_deref(),
        Some("Weekly CI measurement: empty, nothing recorded yet.")
    );
    assert_eq!(charts.merged.reason, None);
    states(&[("writer_records", "unreadable", None)]);
    assert_eq!(
        read(3 * DAY).duration.reason.as_deref(),
        Some("Writer records: unreadable. Harness sessions: unreadable.")
    );
    db.execute("UPDATE throughput_source SET checked=?1", [3 * DAY])
        .unwrap();
    assert_eq!(
        read(4 * DAY).merged.reason.as_deref(),
        Some("Collector: last record of 1970-01-04.")
    );
}

/// An hour collected without the Keeper snapshot shows no item count, not a zero.
#[test]
fn telemetry_shows_no_item_count_for_an_hour_without_a_snapshot() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("landing.db");
    let env = Env::from([("PLANGRAPH_LANDING_DB".into(), path.display().to_string())]);
    let db = Connection::open(path).unwrap();
    db.execute_batch(SCHEMA).unwrap();
    db.execute_batch(
        "INSERT INTO throughput_hourly VALUES ('demo',86400,90000,2,0), ('demo',172800,176400,2,4);
         INSERT INTO throughput_items_gap(repo,bucket) VALUES ('demo',86400);",
    )
    .unwrap();
    let items = read(
        home.path(),
        &env,
        "demo",
        DAY..=3 * DAY,
        std::convert::identity,
        |_| Dimensions::default(),
    )
    .items;
    let values = &items.series[0].values;
    assert_eq!(values.len(), 1);
    assert_eq!((values[0].at, values[0].value), (2 * DAY, 4.0));
}

/// A landing outside the span leaves the pull request's value inside it, and 0 is no number of one.
#[test]
fn telemetry_time_to_merge_looks_only_at_real_pull_requests_inside_the_span() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("
        CREATE TABLE landing(repo TEXT, landed_sha TEXT, parts TEXT, build_started_at TEXT, landed_at TEXT);
        CREATE TABLE throughput_pr_time(repo TEXT, pr INTEGER, landed_sha TEXT, opened INTEGER, ready INTEGER, merged INTEGER);
        CREATE TABLE throughput_landing_membership_gap(repo TEXT, landed_sha TEXT, observed_at INTEGER, reason TEXT);
        INSERT INTO landing VALUES('demo','a','[5]','1970-01-01T22:00:00Z','1970-01-01T23:00:00Z'),
          ('demo','b','[0]','1970-01-02T00:00:00Z','1970-01-02T00:10:00Z');
        INSERT INTO throughput_pr_time VALUES
          ('demo',5,'c',86400,86400,86700), ('demo',0,'d',86400,86400,86900);
        INSERT INTO throughput_landing_membership_gap VALUES
          ('demo','e',86900,'queue_association_unavailable'),
          ('demo','f',86900,'queue_association_unavailable');
    ").unwrap();
    let mut page = Charts::default();
    page.read_merge_time(&db, "demo", DAY, 2 * DAY, &Dimensions::default());
    let point = &page.merge_time.series[0].values[0];
    assert_eq!((point.value, point.samples), (300.0, 1));
    assert_eq!(
        page.merge_time.reason.as_deref(),
        Some("2 landings in this span still wait for their pull request answer.")
    );
}

/// A failed lookup is named beside the count of landings that wait, which stays.
#[test]
fn telemetry_keeps_the_waiting_count_beside_the_failed_lookup() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("landing.db");
    let env = Env::from([("PLANGRAPH_LANDING_DB".into(), path.display().to_string())]);
    let db = Connection::open(path).unwrap();
    db.execute_batch(SCHEMA).unwrap();
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS throughput_landing_membership_gap(
           repo TEXT, landed_sha TEXT, observed_at INTEGER, reason TEXT);
         INSERT INTO throughput_landing_membership_gap VALUES
           ('demo','a',172900,'queue_association_unavailable');",
    )
    .unwrap();
    crate::throughput::sources::tests_table(
        &db,
        "demo",
        chrono::Utc::now().timestamp(),
        &[("forge_lookup", "unreadable", None)],
    );
    let charts = read(
        home.path(),
        &env,
        "demo",
        2 * DAY..=3 * DAY,
        std::convert::identity,
        |_| Dimensions::default(),
    );
    assert_eq!(
        charts.merge_time.reason.as_deref(),
        Some(
            "Pull request lookup: unreadable. \
             1 landing in this span still waits for its pull request answer."
        )
    );
    assert_eq!(
        charts.merged.reason.as_deref(),
        Some("Pull request lookup: unreadable.")
    );
}

/// The page's and the weekly report's reader do not take a missing run folder for an empty one.
#[test]
fn telemetry_run_records_of_a_missing_folder_are_an_error() {
    let home = tempfile::tempdir().unwrap();
    let env = Env::from([(
        "PLANGRAPH_THROUGHPUT_RUNS".into(),
        home.path().join("moved").display().to_string(),
    )]);
    assert!(crate::throughput::runs::Inputs::load(&env).is_err());
    assert!(crate::throughput::runs::Inputs::for_heads(&env, &Default::default()).is_err());
}

/// An empty setting and an empty place in the list name no folder and no file.
#[test]
fn telemetry_empty_run_roots_and_quota_name_nothing() {
    use crate::throughput::runs::Inputs;
    let home = tempfile::tempdir().unwrap();
    let env = |runs: String| {
        Env::from([
            ("PLANGRAPH_THROUGHPUT_RUNS".into(), runs),
            ("PLANGRAPH_THROUGHPUT_QUOTA".into(), String::new()),
        ])
    };
    let runs = home.path().display();
    for listed in [
        format!("{runs}:"),
        format!(":{runs}"),
        format!("::{runs}::"),
    ] {
        let env = env(listed);
        assert!(Inputs::load(&env).is_ok());
        assert!(Inputs::for_heads(&env, &Default::default()).is_ok());
    }
    for none in ["", ":"] {
        let env = env(none.into());
        assert!(Inputs::load(&env).is_ok());
        assert_eq!(
            Inputs::for_heads(&env, &Default::default()).err(),
            Some("Spawner run roots are not configured.".into())
        );
    }
}
