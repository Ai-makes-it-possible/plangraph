use super::{
    database::{query, Db, Items},
    page::{self, Chart, Dimensions},
    run_sessions::Sessions,
    runs::Inputs,
    Arrival, Env, Hour, HOUR,
};
use pg_worker_core::resource_history::{
    harness::{session_tag, Coverage, Observation, Session, Tokens},
    DAY,
};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::PathBuf};

const OLD: &str = "fixture/before";
const SESSION: &str = "private-fixture-session";
const FIRST: &str = "1111111111111111111111111111111111111111";
const SECOND: &str = "2222222222222222222222222222222222222222";
const LANDING: &str = "3333333333333333333333333333333333333333";
const LANDED: i64 = 2 * DAY + 300;
const CUTOFF: i64 = 2 * DAY + HOUR;

struct Fixture {
    root: tempfile::TempDir,
    db: Db,
    conn: Connection,
    env: Env,
}

impl Fixture {
    /// Create a fresh landing database and a separate root for synthetic run records.
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("landing.db");
        let runs = root.path().join("runs");
        fs::create_dir(&runs).unwrap();
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE landing(repo TEXT, landed_sha TEXT, parts TEXT, PRIMARY KEY(repo,landed_sha));",
        )
        .unwrap();
        let env = Env::from([(
            "PLANGRAPH_THROUGHPUT_RUNS".into(),
            runs.display().to_string(),
        )]);
        Self {
            root,
            db: Db(path),
            conn,
            env,
        }
    }

    /// Collect with the real session and accepted-part writers in one database transaction.
    fn collect(&self, repo: &str, rows: Vec<Observation>, trains: &[Arrival]) {
        self.collect_sessions(
            repo,
            Sessions {
                rows,
                ..Sessions::default()
            },
            trains,
        );
    }

    fn collect_sessions(&self, repo: &str, sessions: Sessions, trains: &[Arrival]) {
        let mut inputs = Inputs::load(&self.env).unwrap();
        inputs.index_native_sessions(CUTOFF);
        inputs.sessions = Some(sessions);
        let hours = BTreeMap::from([(DAY, Hour::default()), (2 * DAY, Hour::default())]);
        let items = Items {
            known: true,
            older: BTreeMap::new(),
        };
        self.db
            .store(
                repo,
                CUTOFF,
                &hours,
                (&[], trains),
                (&[], &[], &[]),
                (&inputs, &items, &mut Vec::new()),
            )
            .unwrap();
    }

    /// Record a writer eligible for the exact accepted landing part.
    fn record(&self, run: &str, head: &str) -> PathBuf {
        let dir = self.root.path().join("runs").join(run);
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("record.json"),
            json!({
                "run_id": run, "run_kind": "native-codex", "role": "implement",
                "session_id": SESSION, "final_head": head, "host": "private-fixture-native",
                "started": DAY + 10, "ended": LANDED - 20,
                "review": {"head": head, "verdict": "ACCEPT", "accepted_at": LANDED - 10}
            })
            .to_string(),
        )
        .unwrap();
        dir
    }

    /// Read only durable evidence and allow only fixture equivalents of public labels.
    fn charts(&self, repo: &str) -> Vec<Chart> {
        self.charts_since(repo, DAY)
    }

    fn charts_since(&self, repo: &str, start: i64) -> Vec<Chart> {
        let mut env = self.env.clone();
        env.insert(
            "PLANGRAPH_LANDING_DB".into(),
            self.db.0.display().to_string(),
        );
        let charts = page::read(
            self.root.path(),
            &env,
            repo,
            start..=CUTOFF,
            |dim| Dimensions {
                computer: dim.computer,
                model: approved(dim.model.as_deref(), "model"),
                project: approved(dim.project.as_deref(), "project"),
                ..Dimensions::default()
            },
            |record| Dimensions {
                computer: approved(record["host"].as_str(), "computer"),
                ..Dimensions::default()
            },
        )
        .into_list();
        let encoded = serde_json::to_string(&charts).unwrap();
        for private in [
            "private-fixture-",
            &session_tag(SESSION),
            FIRST,
            SECOND,
            LANDING,
        ] {
            assert!(
                !encoded.contains(private),
                "public charts contain private fixture evidence"
            );
        }
        charts
    }

    fn tokens(&self, repo: &str) -> Chart {
        chart(self.charts(repo), "tokens")
    }

    /// Return the persisted private daily buckets with their original attribution.
    fn daily(&self, repo: &str) -> Vec<Value> {
        query(
            &self.conn,
            "SELECT day,host,model,role,project,tokens,samples
             FROM throughput_harness_daily WHERE repo=?1 ORDER BY day,host,model,role,project",
            repo,
        )
        .unwrap()
    }

    /// Check the durable link and the actual measurements of both accepted parts.
    fn assert_acceptance(&self, repo: &str, linked: Option<&str>, tokens: [Option<u64>; 2]) {
        let links = query(
            &self.conn,
            "SELECT session_id,head FROM throughput_harness_accept WHERE repo=?1 ORDER BY head",
            repo,
        )
        .unwrap();
        let parts = query(
            &self.conn,
            "SELECT head,tokens FROM throughput_accept_part WHERE repo=?1 ORDER BY head",
            repo,
        )
        .unwrap();
        let expected_links: Vec<_> = linked
            .into_iter()
            .map(|head| json!({"session_id":session_tag(SESSION),"head":head}))
            .collect();
        let expected_parts = [FIRST, SECOND]
            .into_iter()
            .zip(tokens)
            .map(|(head, tokens)| json!({"head":head,"tokens":tokens}))
            .collect::<Vec<_>>();
        assert_eq!(links, expected_links, "acceptance links for {repo}");
        assert_eq!(
            parts, expected_parts,
            "accepted-part measurements for {repo}"
        );
    }
}

fn chart(charts: Vec<Chart>, id: &str) -> Chart {
    charts
        .into_iter()
        .find(|chart| serde_json::to_value(chart).unwrap()["id"] == id)
        .unwrap()
}

/// Map the two synthetic private values to approved aggregate labels.
fn approved(value: Option<&str>, label: &str) -> Option<String> {
    let side = match (label, value?) {
        ("model", name) => ["review", "writer"]
            .into_iter()
            .find(|side| name == shipped_model(side))?,
        (_, name) => name.strip_prefix("private-fixture-")?.split_once('-')?.0,
    };
    matches!(side, "review" | "writer").then(|| format!("{side}-{label}"))
}

/// Telemetry exports only shipped model names, so each fixture side uses a different one.
fn shipped_model(side: &str) -> &'static str {
    if side == "review" {
        "claude-sonnet-5-5"
    } else {
        "gpt-6.2-sol"
    }
}

/// Bind each increment to the time and dimensions of its own observation.
fn observation(day: i64, role: &str, total: u64) -> Observation {
    let side = if role == "review" { "review" } else { "writer" };
    let at = day + 60;
    Observation {
        host: format!("private-fixture-{side}-host"),
        observed: at + 1,
        writer_seen: role == "implement",
        session: Session {
            id: session_tag(SESSION),
            started: Some(DAY + 10),
            last: Some(at),
            ended: Some(at),
            branch: Some("codex/batch-private-fixture-branch".into()),
            item: Some(format!("private-fixture-{side}-project:ITEM")),
            role: Some(role.into()),
            model: Some(shipped_model(side).into()),
            tokens: Some(Tokens {
                total,
                ..Tokens::default()
            }),
            ..Session::default()
        },
    }
}

/// Describe a captured train containing the two accepted heads in arrival order.
fn train() -> Arrival {
    Arrival {
        sha: LANDING.into(),
        at: LANDED,
        commits: 2,
        members: vec![(FIRST.into(), vec![]), (SECOND.into(), vec![])],
        items: vec![],
        parts: Some(2),
        part_heads: Some(vec![FIRST.into(), SECOND.into()]),
    }
}

/// Sum all published series for each day, including anonymous aggregate rows.
fn totals(chart: &Chart) -> Vec<(i64, f64)> {
    let mut totals = BTreeMap::new();
    for point in chart.series.iter().flat_map(|series| &series.values) {
        *totals.entry(point.at).or_insert(0.0) += point.value;
    }
    totals.into_iter().collect()
}

/// Apply the chart's approved model, computer and project filters to a released series.
fn filtered(chart: &Chart, side: &str) -> Vec<(i64, f64)> {
    let model = format!("{side}-model");
    let computer = format!("{side}-computer");
    let project = format!("{side}-project");
    chart
        .series
        .iter()
        .filter(|series| {
            series.dimensions.model.as_deref() == Some(model.as_str())
                && series.dimensions.computer.as_deref() == Some(computer.as_str())
                && series.dimensions.project.as_deref() == Some(project.as_str())
        })
        .flat_map(|series| series.values.iter().map(|point| (point.at, point.value)))
        .collect()
}

/// Describe one private bucket without duplicating the producer's projection logic.
fn bucket(day: i64, side: &str, role: &str, tokens: u64) -> Value {
    json!({"day":day,"host":format!("private-fixture-{side}-host"),
        "model":shipped_model(side),"role":role,
        "project":format!("private-fixture-{side}-project"),"tokens":tokens as f64,"samples":1})
}

/// Compare all usage and both filtered series in a single diagnostic.
fn assert_chart(chart: &Chart, all: &[(i64, f64)], review: &[(i64, f64)], writer: &[(i64, f64)]) {
    let total = totals(chart);
    let review_series = filtered(chart, "review");
    let writer_series = filtered(chart, "writer");
    assert_eq!(
        (
            total.as_slice(),
            review_series.as_slice(),
            writer_series.as_slice()
        ),
        (all, review, writer)
    );
}

/// Two cumulative readings publish the two original usage days and filter dimensions.
#[test]
fn cumulative_usage_preserves_daily_attribution() {
    let fixture = Fixture::new();
    fixture.collect(OLD, vec![observation(DAY, "review", 10)], &[]);
    fixture.collect(OLD, vec![observation(2 * DAY, "implement", 15)], &[]);
    let expected_daily = [
        bucket(DAY, "review", "review", 10),
        bucket(2 * DAY, "writer", "implement", 5),
    ];
    assert_eq!(
        fixture.daily(OLD),
        expected_daily,
        "collector daily buckets"
    );
    let chart = fixture.tokens(OLD);
    assert_chart(
        &chart,
        &[(DAY, 10.0), (2 * DAY, 5.0)],
        &[(DAY, 10.0)],
        &[(2 * DAY, 5.0)],
    );
}

#[test]
fn active_and_resumed_sessions_publish_observed_increments() {
    let fixture = Fixture::new();
    let mut active = observation(2 * DAY, "implement", 8);
    active.session.ended = None;
    fixture.collect(OLD, vec![active], &[]);
    assert_eq!(totals(&fixture.tokens(OLD)), [(2 * DAY, 8.0)]);

    let fixture = Fixture::new();
    fixture.collect(OLD, vec![observation(DAY, "implement", 10)], &[]);
    for _ in 0..2 {
        let mut resumed = observation(2 * DAY, "implement", 15);
        resumed.session.ended = None;
        fixture.collect(OLD, vec![resumed], &[]);
        assert_eq!(totals(&fixture.tokens(OLD)), [(DAY, 10.0), (2 * DAY, 5.0)]);
    }
}

#[test]
fn native_ledger_replaces_usage_only_after_its_part_can_be_plotted() {
    let fixture = Fixture::new();
    let run = fixture.record("private-fixture-native", FIRST);
    fs::write(
        run.join("ledger.jsonl"),
        json!({"model":"private-fixture-writer-model","tokens":21}).to_string(),
    )
    .unwrap();
    fixture.collect(OLD, vec![observation(DAY, "implement", 12)], &[]);
    assert_eq!(totals(&fixture.tokens(OLD)), [(DAY, 12.0)]);

    fixture.collect(OLD, vec![], &[train()]);
    assert_eq!(totals(&fixture.tokens(OLD)), [(2 * DAY, 21.0)]);

    fixture
        .conn
        .execute(
            "DELETE FROM throughput_hourly WHERE repo=?1 AND bucket=?2",
            params![OLD, 2 * DAY],
        )
        .unwrap();
    assert_eq!(totals(&fixture.tokens(OLD)), [(DAY, 12.0)]);
}

#[test]
fn partial_fleet_coverage_reaches_both_charts_without_host_details() {
    let fixture = Fixture::new();
    fixture.collect_sessions(
        OLD,
        Sessions {
            rows: vec![observation(DAY, "implement", 12)],
            coverage: BTreeMap::from([
                (
                    "private-fixture-healthy".into(),
                    Coverage {
                        complete: true,
                        ..Coverage::default()
                    },
                ),
                (
                    "private-fixture-timeout".into(),
                    Coverage {
                        reason: Some("timeout".into()),
                        ..Coverage::default()
                    },
                ),
                (
                    "private-fixture-backlog".into(),
                    Coverage {
                        backlog: 5,
                        scan_errors: 2,
                        reason: Some("private-fixture-detail".into()),
                        ..Coverage::default()
                    },
                ),
            ]),
            ..Sessions::default()
        },
        &[],
    );
    let charts = fixture.charts(OLD);
    for id in ["tokens", "duration"] {
        let chart = charts
            .iter()
            .find(|chart| serde_json::to_value(chart).unwrap()["id"] == id)
            .unwrap();
        let reason = chart.reason.as_deref().unwrap_or_default();
        for expected in [
            "Incomplete harness host coverage: 2 of 3 hosts.",
            "Host replies timed out: 1.",
            "Hosts with transcript scan errors: 1.",
            "Hosts with pending session summaries: 1.",
        ] {
            assert!(
                reason.contains(expected),
                "{id} has no {expected:?}: {reason}"
            );
        }
    }
    assert_eq!(totals(&chart(charts, "tokens")), [(DAY, 12.0)]);
}

/// A shared transcript pays for one accepted part before the run records become unavailable.
#[test]
fn accepted_transcript_usage_is_published_once() {
    let fixture = Fixture::new();
    let first = fixture.record("private-fixture-first", FIRST);
    let second = fixture.record("private-fixture-second", SECOND);
    fixture.collect(OLD, vec![observation(DAY, "implement", 12)], &[train()]);
    fixture.assert_acceptance(OLD, Some(FIRST), [Some(12), None]);
    fs::remove_dir_all(first).unwrap();
    fs::remove_dir_all(second).unwrap();
    let chart = fixture.tokens(OLD);
    assert!(chart
        .reason
        .as_deref()
        .unwrap()
        .contains("Accepted writer parts without recorded tokens: 1."));
    assert_eq!(
        totals(&chart),
        [(2 * DAY, 12.0)],
        "the accepted part already contains the transcript charge"
    );
}

#[test]
fn transcript_charge_keeps_later_resume_usage() {
    let fixture = Fixture::new();
    fixture.record("private-fixture-first", FIRST);
    fixture.record("private-fixture-second", SECOND);
    fixture.collect(OLD, vec![observation(DAY, "implement", 12)], &[train()]);
    fixture.assert_acceptance(OLD, Some(FIRST), [Some(12), None]);

    let mut resumed = observation(2 * DAY, "implement", 17);
    resumed.session.last = Some(LANDED + 60);
    resumed.session.ended = None;
    resumed.observed = LANDED + 61;
    fixture.collect(OLD, vec![resumed], &[]);
    assert_eq!(totals(&fixture.tokens(OLD)), [(2 * DAY, 17.0)]);
    let after_landing = chart(fixture.charts_since(OLD, LANDED + 1), "tokens");
    assert_eq!(totals(&after_landing), [(2 * DAY, 5.0)]);
}

/// Later ledger evidence transfers the charge and preserves the earlier non-writer increment.
#[test]
fn native_usage_replaces_only_writer_increments() {
    let fixture = Fixture::new();
    fixture.record("private-fixture-first", FIRST);
    let second = fixture.record("private-fixture-second", SECOND);
    fixture.collect(OLD, vec![observation(DAY, "review", 10)], &[]);
    fixture.collect(OLD, vec![observation(2 * DAY, "implement", 15)], &[train()]);
    fixture.assert_acceptance(OLD, Some(FIRST), [Some(5), None]);
    fs::write(
        second.join("ledger.jsonl"),
        json!({"model":"private-fixture-writer-model","tokens":21}).to_string(),
    )
    .unwrap();
    fixture.collect(OLD, vec![], &[train()]);
    fixture.assert_acceptance(OLD, None, [None, Some(21)]);
    assert_eq!(fixture.daily(OLD), [bucket(DAY, "review", "review", 10)]);
    let chart = fixture.tokens(OLD);
    assert_chart(&chart, &[(DAY, 10.0), (2 * DAY, 21.0)], &[(DAY, 10.0)], &[]);
}

/// Older rows have a single usage bucket and an unkeyed marker cannot suppress it.
#[test]
fn legacy_session_usage_reports_unverifiable_replacement() {
    let fixture = Fixture::new();
    fixture.collect(OLD, vec![], &[]);
    fixture.conn.execute_batch(
        "DROP TABLE throughput_harness_accept;
         CREATE TABLE throughput_harness_replaced(repo TEXT,session_id TEXT,PRIMARY KEY(repo,session_id));",
    ).unwrap();
    let row = observation(DAY, "implement", 7);
    let summary = serde_json::to_string(&row.session).unwrap();
    fixture
        .conn
        .execute(
            "INSERT INTO throughput_harness_session VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                OLD,
                row.session.id,
                DAY,
                row.observed,
                row.host,
                summary,
                "00000000000000000007"
            ],
        )
        .unwrap();
    fixture
        .conn
        .execute(
            "INSERT INTO throughput_harness_replaced VALUES(?1,?2)",
            params![OLD, session_tag(SESSION)],
        )
        .unwrap();
    let chart = fixture.tokens(OLD);
    assert_eq!(totals(&chart), [(DAY, 7.0)]);
    assert!(chart
        .reason
        .as_deref()
        .unwrap()
        .contains("Legacy harness replacement evidence cannot be verified."));
}
