//! Storage and views on PostgreSQL with synthetic rows and hand-computed values.
use chrono::{DateTime, NaiveDate, Utc};
use pg_telemetry::github_ingest::{self as ingest, daily, persist};
use postgres::{Client, NoTls};
use serde_json::{json, Value};

use crate::source::{job, pull, run, Recorded};

const REPO: &str = "owner/name";
pub const SINCE: &str = "2026-03-01T00:00:00Z";
pub const PULLS: &str = "pulls?state=all&sort=updated&direction=desc&per_page=100&page=1";
pub const REFS: &str = "activity?ref=refs/heads/main&time_period=month&per_page=100";

pub struct Db {
    pub client: Client,
    pub schema: String,
}

impl Db {
    pub fn new(name: &str) -> Db {
        let dsn = std::env::var("PG_TELEMETRY_TEST_DSN")
            .expect("PG_TELEMETRY_TEST_DSN must name a test database");
        let mut client = Client::connect(&dsn, NoTls).unwrap();
        let schema = format!("\"ingest_{name}_{}\"", std::process::id());
        client
            .batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE"))
            .unwrap();
        client.batch_execute(&ingest::schema_sql(&schema)).unwrap();
        Db { client, schema }
    }

    pub fn ingest(&mut self, source: &mut Recorded) -> persist::Summary {
        let now: DateTime<Utc> = "2026-03-10T00:00:00Z".parse().unwrap();
        persist::ingest(
            source,
            &mut self.client,
            &self.schema,
            REPO,
            now,
            Some(SINCE),
        )
        .unwrap()
    }

    /// Every row of a query as JSON, in the query's order.
    pub fn rows(&mut self, query: &str) -> Vec<Value> {
        let query = query.replace("{s}", &self.schema);
        self.client
            .query(
                &format!("SELECT row_to_json(q)::text FROM ({query}) q"),
                &[],
            )
            .unwrap()
            .iter()
            .map(|row| serde_json::from_str(&row.get::<_, String>(0)).unwrap())
            .collect()
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        let drop = format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema);
        let _ = self.client.batch_execute(&drop);
    }
}

/// Empty listings for the sources a case does not fill.
pub fn empty() -> Recorded {
    let mut source = Recorded::default();
    source
        .answer(PULLS, json!([]))
        .answer(REFS, json!([]))
        .answer(
            &format!("commits?sha=main&since={SINCE}&per_page=100&page=1"),
            json!([]),
        );
    source.runs(SINCE, &[]);
    source
}

/// A pull request that is closed, merged when `merged` names a time.
fn closed(number: u64, head: &str, merged: Option<&str>) -> Value {
    let mut row = pull(number, head, "2026-03-03T00:00:00Z");
    row["state"] = json!("closed");
    row["closed_at"] = json!(merged.unwrap_or("2026-03-03T00:00:00Z"));
    row["merged_at"] = json!(merged);
    row
}

#[test]
#[ignore = "needs PostgreSQL in PG_TELEMETRY_TEST_DSN"]
fn baseline_views_bind_heads_selection_and_landing_evidence() {
    let mut db = Db::new("views");
    let mut source = empty();
    // 1 merged directly after two heads; 2 the batch; 3 a recorded part; 4 an unrecorded part.
    source.answer(PULLS, json!([pull(1, "red", "2026-03-02T00:00:00Z")]));
    db.ingest(&mut source);
    source.answer(
        PULLS,
        json!([
            closed(1, "green", Some("2026-03-02T03:00:00Z")),
            closed(2, "batch", Some("2026-03-02T12:00:00Z")),
            closed(3, "part", None),
            closed(4, "other", None),
        ]),
    );
    let mut red = run(8, 1, "red", "completed", Some("failure"));
    red["created_at"] = json!("2026-03-01T12:00:00Z");
    // A newer run of the branch exists when job 80 is cancelled.
    let green = run(9, 1, "green", "completed", Some("success"));
    let mut late = run(10, 1, "red", "completed", Some("failure"));
    late["updated_at"] = json!("2026-03-02T02:00:00Z");
    source.runs(SINCE, &[red.clone(), green.clone(), late.clone()]);
    source.attempt(
        red,
        &[job(80, Some("cancelled"), Some("2026-03-02T00:30:00Z"))],
    );
    source.attempt(
        green,
        &[job(90, Some("success"), Some("2026-03-02T01:00:00Z"))],
    );
    source.attempt(
        late,
        &[job(100, Some("cancelled"), Some("2026-03-02T00:15:00Z"))],
    );
    source.selection(9, 1, 900, r#"{"rust":"true"}"#);
    source.answer(
        REFS,
        json!([{"id": 1, "ref": "refs/heads/main", "before": "a", "after": "merged",
                "timestamp": "2026-03-02T03:00:00Z", "activity_type": "force_push"}]),
    );
    db.ingest(&mut source);
    let parts = [(3, "part".to_string()), (4, "moved".to_string())];
    daily::record_parts(&mut db.client, &db.schema, REPO, 2, &parts).unwrap();

    assert_eq!(
        db.rows(
            "SELECT number, batch_pr, lead_seconds, gap FROM {s}.v_pr_lead_time ORDER BY number"
        ),
        [
            json!({"number": 1, "batch_pr": null, "lead_seconds": 97200.0, "gap": false}),
            json!({"number": 2, "batch_pr": null, "lead_seconds": 129600.0, "gap": false}),
            json!({"number": 3, "batch_pr": 2, "lead_seconds": 129600.0, "gap": false}),
            json!({"number": 4, "batch_pr": null, "lead_seconds": null, "gap": false}),
        ]
    );
    // The late red of the old head does not move the wait of the merged one.
    assert_eq!(
        db.rows("SELECT number, wait_seconds FROM {s}.v_wait_after_green WHERE number = 1"),
        [json!({"number": 1, "wait_seconds": 7200.0})]
    );
    // Job 80: 1800 s superseded by run 9 or 10; job 100: cancelled before either was newer.
    assert_eq!(
        db.rows(
            "SELECT outcome, cause, jobs, job_hours, unknown FROM {s}.v_ci_cost
             ORDER BY outcome, cause"
        ),
        [
            json!({"outcome": "cancelled", "cause": "superseded", "jobs": 1,
                   "job_hours": 0.5, "unknown": 0}),
            json!({"outcome": "cancelled", "cause": "unknown", "jobs": 1,
                   "job_hours": 0.25, "unknown": 0}),
            json!({"outcome": "success", "cause": null, "jobs": 1,
                   "job_hours": 1.0, "unknown": 0}),
        ]
    );
    assert_eq!(
        db.rows(
            "SELECT heads_observed, red_heads, reruns, heads_without_run FROM {s}.v_fix_rounds
             WHERE number = 1"
        ),
        [json!({"heads_observed": 2, "red_heads": 1, "reruns": 0, "heads_without_run": 0})]
    );
    assert_eq!(
        db.rows("SELECT kind, run_id, red FROM {s}.v_red_main"),
        [json!({"kind": "force_push", "run_id": null, "red": null})]
    );
    assert_eq!(
        db.rows("SELECT unknown FROM {s}.v_coverage WHERE source = 'selector'"),
        [json!({"unknown": 2})]
    );

    let day = NaiveDate::from_ymd_opt(2026, 3, 2).unwrap();
    daily::daily(&mut db.client, &db.schema, REPO, day, day).unwrap();
    daily::daily(&mut db.client, &db.schema, REPO, day, day).unwrap();
    assert_eq!(
        db.rows(
            "SELECT metric, value, unknown FROM {s}.baseline_daily
             WHERE metric IN ('ci_job_hours', 'merged_prs', 'red_main_updates') ORDER BY metric"
        ),
        [
            json!({"metric": "ci_job_hours", "value": 1.75, "unknown": 0}),
            json!({"metric": "merged_prs", "value": 2.0, "unknown": 0}),
            json!({"metric": "red_main_updates", "value": 0.0, "unknown": 1}),
        ]
    );

    // An unreadable source flags its views and leaves its daily numbers unknown, not zero.
    source.forget(PULLS);
    assert_eq!(db.ingest(&mut source).gaps, ["pulls pulls"]);
    assert_eq!(
        db.rows("SELECT gap FROM {s}.v_pr_lead_time WHERE number = 1"),
        [json!({"gap": true})]
    );
    daily::daily(&mut db.client, &db.schema, REPO, day, day).unwrap();
    assert_eq!(
        db.rows("SELECT value, unknown FROM {s}.baseline_daily WHERE metric = 'merged_prs'"),
        [json!({"value": null, "unknown": 1})]
    );
}
