use super::*;
use crate::throughput::database::SCHEMA;
use serde_json::json;

/// Missing and unpopulated collectors differ from a date range with no observations.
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
    assert_eq!(read().items.missing, inactive);
    let db = Connection::open(path).unwrap();
    db.execute_batch(SCHEMA).unwrap();
    db.execute(
        "INSERT INTO throughput_hourly VALUES ('other',86400,90000,2,3)",
        [],
    )
    .unwrap();
    assert_eq!(read().items.missing, inactive);
    db.execute(
        "INSERT INTO throughput_hourly VALUES ('demo',86400,90000,2,3)",
        [],
    )
    .unwrap();
    let items = read().items;
    assert_ne!(items.missing, inactive);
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
        json!({"final_head":"one","review":{"verdict":"ACCEPT","head":"one"},"started":86400,"review_rounds":1}),
        json!({"final_head":"two","review":{"verdict":"ACCEPT","head":"two"},"started":86410,"review_rounds":2}),
    ];
    page.writers(&landings, records.iter(), |_| Dimensions::default());
    let Charts {
        merged,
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
