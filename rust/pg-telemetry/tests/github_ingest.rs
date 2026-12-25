#[path = "github_ingest/source.rs"]
mod source;
#[path = "github_ingest/views.rs"]
mod views;

use chrono::{DateTime, Duration, Utc};
use pg_telemetry::github_ingest::{self as ingest, cli, daily, Known};
use serde_json::json;
use source::{job, pull, run, Recorded, NOW};
use views::{empty, Db, PULLS, REFS};

use views::SINCE;

fn two_attempts() -> Recorded {
    let mut source = Recorded::default();
    source.runs(SINCE, &[run(7, 2, "aaa", "completed", Some("success"))]);
    let done = Some("2026-03-02T00:30:00Z");
    source.attempt(
        run(7, 1, "aaa", "completed", Some("failure")),
        &[job(70, Some("failure"), done)],
    );
    source.attempt(
        run(7, 2, "aaa", "completed", Some("success")),
        &[job(71, Some("success"), done)],
    );
    source
}

#[test]
fn ci_watch_and_ingest_share_attempt_specific_reads() {
    let mut source = two_attempts();
    let scope = ingest::runs(&mut source, SINCE, NOW, &Known::default());
    assert_eq!(scope.failures, []);
    for number in [1, 2] {
        assert!(source.calls.contains(&pg_github_read::attempt(7, number)));
        let jobs = format!("{}&page=1", pg_github_read::attempt_jobs(7, number));
        assert!(source.calls.contains(&jobs));
    }
    let seen: Vec<_> = scope
        .rows
        .iter()
        .map(|row| (row.attempt, row.conclusion.as_deref(), row.jobs[0].id))
        .collect();
    assert_eq!(seen, [(1, Some("failure"), 70), (2, Some("success"), 71)]);
}

#[test]
fn a_failed_inner_page_leaves_no_pull_and_no_cursor() {
    let mut source = Recorded::default();
    let full: Vec<_> = (0..100)
        .map(|n| pull(n, "aaa", "2026-03-05T00:00:00Z"))
        .collect();
    let endpoint = "pulls?state=all&sort=updated&direction=desc&per_page=100";
    source.answer(&format!("{endpoint}&page=1"), json!(full));
    let scope = ingest::pulls(&mut source, SINCE);
    assert!(scope.rows.is_empty());
    assert_eq!(scope.watermark, None);
    assert_eq!(scope.failures[0].scope, "pulls");

    source.answer(
        &format!("{endpoint}&page=2"),
        json!([pull(200, "bbb", "2026-02-01T00:00:00Z")]),
    );
    let scope = ingest::pulls(&mut source, SINCE);
    assert_eq!(scope.rows.len(), 100);
    assert_eq!(scope.watermark.as_deref(), Some("2026-03-05T00:00:00Z"));
}

#[test]
fn an_unreadable_attempt_is_left_out_whole_and_holds_the_runs_cursor() {
    let mut source = two_attempts();
    source.forget(&format!("{}&page=1", pg_github_read::attempt_jobs(7, 2)));
    let scope = ingest::runs(&mut source, SINCE, NOW, &Known::default());
    assert_eq!(scope.rows.len(), 1);
    assert_eq!(scope.rows[0].attempt, 1);
    assert_eq!(scope.watermark, None);
    assert_eq!(scope.failures[0].scope, "7/2");
}

#[test]
fn a_listing_past_the_api_bound_is_split_into_smaller_windows() {
    let mut source = Recorded::default();
    let mid = "2026-03-05T12:00:00Z";
    let early = run(7, 1, "aaa", "completed", Some("success"));
    let late = run(8, 1, "bbb", "completed", Some("success"));
    source.window(SINCE, NOW, 1500, &[]);
    source.window(SINCE, mid, 1, std::slice::from_ref(&early));
    source.window(mid, NOW, 1, std::slice::from_ref(&late));
    source.attempt(early, &[]);
    source.attempt(late, &[]);
    let scope = ingest::runs(&mut source, SINCE, NOW, &Known::default());
    assert_eq!(scope.failures, []);
    let read: Vec<_> = scope.rows.iter().map(|row| row.run_id).collect();
    assert_eq!(read, [7, 8]);
}

#[test]
fn completed_attempts_are_not_read_again_and_open_ones_are() {
    let mut source = two_attempts();
    source.attempt(
        run(5, 1, "old", "in_progress", None),
        &[job(50, None, None)],
    );
    let known = Known {
        done: [(7, 1)].into(),
        open: [(5, 1)].into(),
    };
    let scope = ingest::runs(&mut source, SINCE, NOW, &known);
    let read: Vec<_> = scope
        .rows
        .iter()
        .map(|row| (row.run_id, row.attempt))
        .collect();
    assert_eq!(read, [(5, 1), (7, 2)]);
    assert_eq!(scope.watermark.as_deref(), Some("2026-03-02T00:00:00Z"));
}

#[test]
fn the_selector_is_the_attempts_own_artifact_or_unknown() {
    let mut source = two_attempts();
    source.selection(7, 2, 900, r#"{"rust":"true"}"#);
    let scope = ingest::runs(&mut source, SINCE, NOW, &Known::default());
    assert_eq!(scope.rows[0].selector, None);
    assert_eq!(
        scope.rows[1].selector.as_deref(),
        Some(r#"{"rust":"true"}"#)
    );

    source.selection(7, 2, 900, "not json");
    let scope = ingest::runs(&mut source, SINCE, NOW, &Known::default());
    assert_eq!(scope.rows[1].selector, None);

    source.forget("actions/runs/7/artifacts?per_page=100&page=1");
    let scope = ingest::runs(&mut source, SINCE, NOW, &Known::default());
    assert!(scope.rows.is_empty());
    assert_eq!(scope.failures.len(), 2);
}

#[test]
fn refs_and_commits_carry_updates_and_plan_item_trailers() {
    let mut source = Recorded::default();
    source.answer(
        "activity?ref=refs/heads/main&time_period=month&per_page=100",
        json!([{"id": 1, "ref": "refs/heads/main", "before": "a", "after": "b",
                "timestamp": "2026-03-02T00:00:00Z", "activity_type": "force_push"},
               {"id": 0, "ref": "refs/heads/main", "before": "z", "after": "a",
                "timestamp": "2026-02-01T00:00:00Z", "activity_type": "push"}]),
    );
    let refs = ingest::refs(&mut source, SINCE);
    assert_eq!(refs.rows.len(), 1);
    assert_eq!(refs.rows[0].kind, "force_push");
    source.answer(
        &format!("commits?sha=main&since={SINCE}&per_page=100&page=1"),
        json!([{"sha": "b", "commit": {
            "committer": {"date": "2026-03-02T00:00:00Z"},
            "message": "Subject\n\nPlan-Item: demo:A\nPlan-Item-Part: demo:B\n"}}]),
    );
    let commits = ingest::commits(&mut source, SINCE);
    assert_eq!(commits.rows[0].plan_items, ["demo:A"]);
    assert_eq!(
        ingest::commits(&mut Recorded::default(), SINCE).watermark,
        None
    );
}

#[test]
fn a_refresh_starts_behind_its_cursor_or_at_the_lookback() {
    let now: DateTime<Utc> = "2026-03-20T00:00:00Z".parse().unwrap();
    let (overlap, lookback) = (Duration::days(1), Duration::days(14));
    let from = |cursor| ingest::since(cursor, now, overlap, lookback);
    assert_eq!(from(Some("2026-03-10T12:00:00Z")), "2026-03-09T12:00:00Z");
    assert_eq!(from(None), "2026-03-06T00:00:00Z");
}

#[test]
fn the_commands_refuse_bad_arguments_and_write_only_with_the_writer_dsn() {
    let args = |line: &str| {
        line.split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        cli::parse(&args("ingest --repo owner/name")),
        Ok(cli::Command::Ingest {
            repo: "owner/name".into(),
            since: None
        })
    );
    for refused in [
        "ingest",
        "ingest --repo name",
        "ingest --repo ../name",
        "ingest --repo owner/name/..",
        "ingest --repo owner/name?x=1",
        "ingest --repo owner/name --since yesterday",
        "ingest --repo owner/name --day 2026-03-01",
        "daily --repo owner/name --day soon",
        "parts --repo owner/name --batch-pr 1",
    ] {
        assert!(cli::parse(&args(refused)).is_err(), "{refused}");
    }
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pg-telemetry"))
        .args(["ingest", "--repo", "owner/name"])
        .env_remove("PG_TELEMETRY_WRITER_DSN_FILE")
        .env_remove("PG_TELEMETRY_SCHEMA")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("PG_TELEMETRY_WRITER_DSN_FILE"));
}

#[test]
fn the_schema_names_every_view_and_the_ledger_takes_the_manifests_parts() {
    let sql = ingest::schema_sql("\"telemetry\"");
    assert!(!sql.contains("{schema}"));
    for view in [
        "v_pr_lead_time",
        "v_wait_after_green",
        "v_ci_cost",
        "v_fix_rounds",
        "v_red_main",
        "v_coverage",
    ] {
        assert!(
            sql.contains(&format!("VIEW \"telemetry\".{view} AS")),
            "{view}"
        );
    }
    assert_eq!(
        daily::manifest_parts(r#"{"parts":[{"pr":4,"head":"abc","own":{}}]}"#),
        Ok(vec![(4, "abc".to_string())])
    );
    for refused in ["{}", r#"{"parts":[]}"#, r#"{"parts":[{"pr":4}]}"#] {
        assert!(daily::manifest_parts(refused).is_err(), "{refused}");
    }
}

#[test]
#[ignore = "needs PostgreSQL in PG_TELEMETRY_TEST_DSN"]
fn refresh_is_attempt_complete_atomic_and_idempotent() {
    let mut db = Db::new("refresh");
    let mut source = empty();
    source.answer(PULLS, json!([pull(1, "aaa", "2026-03-02T00:00:00Z")]));
    source.runs(SINCE, &[run(7, 1, "aaa", "in_progress", None)]);
    source.attempt(
        run(7, 1, "aaa", "in_progress", None),
        &[job(70, None, None)],
    );
    source.forget(REFS);
    let first = db.ingest(&mut source);
    assert_eq!(first.gaps, ["refs refs"]);
    assert_eq!(
        db.rows("SELECT source, open_gaps FROM {s}.v_coverage WHERE source = 'refs'"),
        [json!({"source": "refs", "open_gaps": 1})]
    );
    let again = db.ingest(&mut source);
    assert_eq!(again.rows, 0, "no new data writes nothing");

    // The run finishes, a second attempt appears and the refs read again.
    source.answer(REFS, json!([]));
    source.runs(SINCE, &[run(7, 2, "aaa", "completed", Some("success"))]);
    let done = Some("2026-03-02T00:30:00Z");
    source.attempt(
        run(7, 1, "aaa", "completed", Some("failure")),
        &[job(70, Some("failure"), done)],
    );
    source.attempt(
        run(7, 2, "aaa", "completed", Some("success")),
        &[job(71, Some("success"), done)],
    );
    source.forget(&format!("{}&page=1", pg_github_read::attempt_jobs(7, 2)));
    assert_eq!(db.ingest(&mut source).gaps, ["runs 7/2"]);
    assert_eq!(
        db.rows("SELECT attempt, status FROM {s}.ci_run ORDER BY attempt"),
        [json!({"attempt": 1, "status": "completed"})],
        "an attempt with an unreadable page is not stored in part"
    );
    source.attempt(
        run(7, 2, "aaa", "completed", Some("success")),
        &[job(71, Some("success"), done)],
    );
    assert_eq!(db.ingest(&mut source).gaps, Vec::<String>::new());
    assert_eq!(
        db.rows("SELECT count(*) AS open FROM {s}.ingest_gap WHERE closed_at IS NULL"),
        [json!({"open": 0})]
    );
    assert_eq!(
        db.rows("SELECT count(*) AS pending FROM {s}.ingest_pending"),
        [json!({"pending": 0})]
    );
    assert_eq!(db.ingest(&mut source).rows, 0);

    // The report role reads the tables and cannot write them.
    let (schema, role) = (
        db.schema.clone(),
        format!("ingest_reader_{}", std::process::id()),
    );
    db.client
        .batch_execute(&format!(
            "DROP ROLE IF EXISTS {role}; CREATE ROLE {role};
             GRANT USAGE ON SCHEMA {schema} TO {role};
             GRANT SELECT ON ALL TABLES IN SCHEMA {schema} TO {role};
             SET ROLE {role};"
        ))
        .unwrap();
    assert_eq!(
        db.rows("SELECT count(*) AS runs FROM {s}.ci_run"),
        [json!({"runs": 2})]
    );
    let refused = db
        .client
        .batch_execute(&format!("DELETE FROM {schema}.ci_run"))
        .unwrap_err();
    assert_eq!(refused.code().map(|code| code.code()), Some("42501"));
    db.client
        .batch_execute(&format!(
            "RESET ROLE; DROP OWNED BY {role}; DROP ROLE {role};"
        ))
        .unwrap();
}
