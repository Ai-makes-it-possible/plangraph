use postgres::{Client, NoTls};
use serde_json::json;
use std::io::Write;
use std::process::Stdio;

#[path = "../../test_support/python.rs"]
mod test_python;

mod history;

const REQUIRED: &str = "PG_TELEMETRY_TEST_DSN is required";

/// A database test never runs without an address: an unset or blank one fails it.
fn test_dsn(value: Option<String>) -> Result<String, &'static str> {
    value.filter(|dsn| !dsn.trim().is_empty()).ok_or(REQUIRED)
}

/// The address of the disposable database this run owns.
fn required_dsn() -> String {
    test_dsn(std::env::var("PG_TELEMETRY_TEST_DSN").ok()).expect(REQUIRED)
}

#[test]
fn telemetry_parity_refuses_absent_database() {
    for absent in [None, Some(""), Some("  ")] {
        assert_eq!(
            test_dsn(absent.map(str::to_owned)),
            Err(REQUIRED),
            "{absent:?}"
        );
    }
    assert_eq!(test_dsn(Some("host=db".into())), Ok("host=db".into()));
}

/// The report must keep connection diagnostics private even when DSN parsing fails.
#[test]
fn a_malformed_reader_dsn_returns_a_redacted_connection_error() {
    let error = pg_telemetry::report("port=invalid password=fixture-only", "keeper", None)
        .expect_err("a nonnumeric PostgreSQL port must be rejected");
    assert_eq!(error, "cannot connect to keeper PostgreSQL");
}

/// Read the ready view from this run's fixture schema.
fn keeper_ready(fixture: &mut Client, schema: &str) -> serde_json::Value {
    let input: String = fixture
        .query_one(
            &format!(
                "SELECT json_agg(row_to_json(i))::text FROM
           (SELECT items.*, ARRAY(SELECT dst FROM {schema}.edges WHERE src=items.key) AS depends_on
            FROM {schema}.items) i"
            ),
            &[],
        )
        .unwrap()
        .get(0);
    let mut python = test_python::command()
        .args(["-c", "import json,sys; from plangraph.views import ready; items=json.load(sys.stdin); print(json.dumps([[i['key'] for i in ready(items,agent=agent)] for agent in (False,True)]))"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    python
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = python.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Compare reports using a private schema and a restricted reader role.
#[test]
#[ignore = "requires PG_TELEMETRY_TEST_DSN"]
fn keeper_queries_share_the_full_graph_and_report_unknown_idle() {
    let dsn = required_dsn();
    let names = tempfile::Builder::new()
        .prefix("baseline_fixture_")
        .rand_bytes(16)
        .tempdir()
        .unwrap();
    let schema = names
        .path()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    let role = format!("{schema}_reader");
    let mut fixture = Client::connect(&dsn, NoTls).unwrap();
    fixture
        .batch_execute(&format!(
            r#"CREATE SCHEMA {schema};
             CREATE ROLE {role};
             CREATE TABLE {schema}.items
               (key text, project text, state text, kind text, operator bigint, priority bigint, estimate_h float8,
                wait text, claimed_by text, lease_until text, updated_at text, created_at text,
                corrects text, note text, description text, done_criteria text);
             CREATE TABLE {schema}.alerts
               (id bigint, kind text, key text, code text, msg text, first_seen text, last_seen text,
                n bigint, state text);
             CREATE TABLE {schema}.edges (src text, dst text);
             CREATE TABLE {schema}.events
               (key text, ts text, type text, seq bigint, payload text DEFAULT '{{}}');
             INSERT INTO {schema}.items VALUES
               ('a:HIGH','a','open','lane',0,9,3), ('a:TIE','a','open','lane',0,9,1),
               ('a:MANUAL','a','open','operator_task',0,10,0), ('b:LOW','b','open','lane',0,2,1),
               ('a:MIDDLE','a','open','lane',0,8,1), ('a:TAIL','a','open','lane',0,10,1),
               ('a:DEAD','a','cancelled','lane',0,10,1), ('b:BLOCKED','b','open','lane',0,8,1),
               ('a:OLD','a','done','lane',0,1,1), ('a:CYCLE1','a','open','lane',0,1,1),
               ('b:CYCLE2','b','open','lane',0,1,1);
             INSERT INTO {schema}.edges VALUES
               ('a:MIDDLE','b:LOW'), ('a:TAIL','a:MIDDLE'), ('a:TAIL','b:LOW'),
               ('a:HIGH','a:OLD'), ('b:BLOCKED','a:DEAD'),
               ('a:CYCLE1','b:CYCLE2'), ('b:CYCLE2','a:CYCLE1');
             INSERT INTO {schema}.events (key, ts, type, seq) VALUES
               ('b:LOW','2020-01-01T00:00:00Z','created',1),
               ('b:LOW','2025-01-01T00:00:00Z','heartbeat',2),
               ('a:MIDDLE','2025-01-01T00:00:00Z','heartbeat',3);
             INSERT INTO {schema}.events
             SELECT key, to_char(date_trunc('week', transaction_timestamp() AT TIME ZONE 'UTC')
                              - days_ago, 'YYYY-MM-DD"T"HH24:MI:SS"Z"'),
                    'review_passed', seq + week_seq, payload
             FROM (VALUES ('a:OLD', 4, '{{"flags":{{"seats_missing":{{"reason":"coverage"}}}}}}'),
                          ('a:OLD', 5, '{{}}')) AS closes(key, seq, payload)
             CROSS JOIN (VALUES (interval '4 days', 0), (interval '0 days', 2)) AS weeks(days_ago, week_seq);
             GRANT USAGE ON SCHEMA {schema} TO {role};
             GRANT SELECT ON ALL TABLES IN SCHEMA {schema} TO {role};"#
        ))
        .unwrap();

    let mut reader = dsn.parse::<postgres::Config>().unwrap();
    reader.options(&format!("-c role={role}"));
    let mut reader = reader.connect(NoTls).unwrap();
    let report = pg_telemetry::report_client(&mut reader, &schema, None);
    let recent = pg_telemetry::report_client(&mut reader, &schema, Some("2024-01-01T00:00:00Z"));
    let parity = keeper_ready(&mut fixture, &schema);
    fixture
        .batch_execute(&format!("DROP SCHEMA {schema} CASCADE; DROP ROLE {role};"))
        .unwrap();
    let report = report.unwrap();
    let recent = recent.unwrap();
    let flow = &report["q_keeper_flow"]["value"];
    assert_eq!(recent["q_keeper_flow"], report["q_keeper_flow"]);
    assert_eq!(recent["event_counts"]["n"], 6);
    assert_eq!(report["event_counts"]["n"], 7);
    let weekly = &report["weekly_seats_missing"];
    assert_eq!(weekly["review_closes"], 2);
    assert_eq!(weekly["seats_missing"], 1);
    assert_eq!(weekly["share"], 0.5);
    assert_eq!(weekly["unknown"], 0);
    assert_eq!(flow["ready"], parity[0]);
    assert_eq!(flow["ready_agent"], parity[1]);
    assert_eq!(
        flow["ready"],
        json!(["b:LOW", "a:MANUAL", "a:TIE", "a:HIGH"])
    );
    assert_eq!(flow["ready_agent"], json!(["b:LOW", "a:TIE", "a:HIGH"]));
    assert_eq!(
        flow["state_counts"],
        json!({
            "a": {"open": 6, "claimed": 0, "in_review": 0, "done": 1, "cancelled": 1},
            "b": {"open": 3, "claimed": 0, "in_review": 0, "done": 0, "cancelled": 0}
        })
    );
    assert_eq!(flow["top_priority_ties"], json!(["a:TIE", "a:HIGH"]));
    assert_eq!(
        flow["lower_priority_dependencies"],
        json!([
            ["a:MIDDLE", "b:LOW"],
            ["a:TAIL", "a:MIDDLE"],
            ["a:TAIL", "b:LOW"]
        ])
    );
    let fanout = &report["q_critical_fanout"];
    assert_eq!(fanout["value"][0]["key"], "b:LOW");
    assert_eq!(fanout["value"][0]["reach"], 2);
    assert!(fanout["value"][0]["idle_age_s"].as_i64().unwrap() > 100_000_000);
    assert_eq!(fanout["value"][1]["key"], "a:CYCLE1");
    assert_eq!(fanout["value"][1]["reach"], 1);
    assert_eq!(fanout["unknown"], 3);
}
