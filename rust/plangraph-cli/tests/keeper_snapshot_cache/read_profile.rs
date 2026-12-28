//! Attribute live-size Keeper requests to individual PostgreSQL statements.
use super::{
    fixture::Fixture,
    read_trace::{observe, observe_statements, Samples, Trace},
};
use plangraph_cli::keeper_deployment_schema::{DECISION_ROWS, INSTALL};
use pyo3::types::PyAnyMethods;
use serde_json::Value;
use std::{collections::BTreeMap, time::Instant};

const OPEN_SHOW: &str = "show/demo:K3170";
const ROUTES: [&str; 4] = ["ready", "ready?fmt=json", "show/demo:K2", OPEN_SHOW];

/// Load the live-size data and record its observed shape.
pub(super) fn seed(f: &mut Fixture) {
    f.sql(INSTALL);
    f.sql(DECISION_ROWS);
    f.sql(include_str!("live_read_seed.sql"));
    let pr: String =
        f.db.query_one(
            "SELECT payload::jsonb #>> '{ref,prs,0,pr}' FROM events
         WHERE key='demo:K2' AND type='evidence_added'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(pr, "2", "the seeded landing proof belongs to its item");
    // The embedded daemon uses the file decision adapter by default.
    let decisions: String =
        f.db.query_one(
            "SELECT string_agg(line, E'\\n' ORDER BY id) || E'\\n' FROM decision_rows",
            &[],
        )
        .unwrap()
        .get(0);
    std::fs::write(f.root.path().join("decisions.md"), decisions).unwrap();
    let counts: String =
        f.db.query_one(
            "SELECT jsonb_build_object(
            'states',(SELECT jsonb_object_agg(state,n) FROM
                (SELECT state,count(*) n FROM items GROUP BY state) groups),
            'event_head',(SELECT max(seq) FROM events),
            'aliases',(SELECT count(*) FROM aliases),
            'decisions',(SELECT count(*) FROM decision_rows),
            'evidence_bytes',(SELECT sum(octet_length(ref)+octet_length(detail)) FROM evidence),
            'deployments',(SELECT count(*) FROM keeper_deployment),
            'landings',(SELECT count(*) FROM landing_trains))::text",
            &[],
        )
        .unwrap()
        .get(0);
    println!("KEEPER_READ_DATA {counts}");
}

/// Attribute one read path's timings to each phase with plans kept out of the samples.
fn measure(f: &Fixture, trace: &Trace, route: &str, path: &str, write: bool) {
    let mut rows = BTreeMap::<&str, Vec<(f64, usize)>>::new();
    for i in 0..25 {
        let priority = 3 + i % 2;
        if write {
            f.mutate(|store, router| {
                store
                    .call_method1("set_priority", (router, "demo:K3170", priority))
                    .map(drop)
            });
        }
        let captures = f.probes.captures.count();
        *trace.lock().unwrap() = Samples::default();
        let started = Instant::now();
        let reply = f.get(route, "reader");
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(
            reply.status,
            200,
            "{route}: {}",
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(f.probes.captures.count(), captures, "{path} {route}");
        if write && route == OPEN_SHOW {
            assert!(String::from_utf8_lossy(&reply.body).contains(&format!("prio {priority} |")));
        }
        let samples = trace.lock().unwrap();
        let mut record = |phase, elapsed, statements| {
            rows.entry(phase).or_default().push((elapsed, statements));
        };
        record("total", elapsed, samples.statements.len());
        record(
            "to_dispatch",
            samples.dispatch.unwrap().as_secs_f64() * 1000.0,
            samples.dispatch_statements,
        );
        for phase in [
            "connection",
            "authentication",
            "graph_load",
            "key_load",
            "queries",
            "compute",
            "context",
            "git_work",
            "text",
            "audit_write",
        ] {
            record(
                phase,
                samples
                    .phases
                    .get(phase)
                    .copied()
                    .unwrap_or_default()
                    .as_secs_f64()
                    * 1000.0,
                samples
                    .phase_statements
                    .get(phase)
                    .copied()
                    .unwrap_or_default(),
            );
        }
    }
    for (phase, values) in &mut rows {
        // Each SQL statement adds an estimated 1 ms network round trip to its sample.
        values.sort_by(|a, b| (a.0 + a.1 as f64).total_cmp(&(b.0 + b.1 as f64)));
        let ((p50, sql50), (p95, sql95)) = (values[12], values[23]);
        println!(
            "KEEPER_READ_PHASE {path} {route} {phase} n=25 p50_ms={:.3} p50_sql={sql50} p95_ms={:.3} p95_sql={sql95} p50_local_ms={p50:.3} p95_local_ms={p95:.3}",
            p50+sql50 as f64, p95+sql95 as f64
        );
    }
}

/// Print the cost estimate and execution time beside the plan.
fn print_plan(label: &str, plan: &Value) {
    let root = &plan[0];
    let cost = root["Plan"]["Total Cost"]
        .as_f64()
        .expect("EXPLAIN total cost");
    let execution_ms = root["Execution Time"]
        .as_f64()
        .expect("EXPLAIN execution time");
    println!(
        "KEEPER_READ_PLAN {label} total_cost={cost:.2} execution_ms={execution_ms:.3} plan={root}"
    );
}

/// Record the request's SQL in a separate EXPLAIN request.
fn explain(f: &Fixture, trace: &Trace, path: &str) {
    for route in ROUTES {
        *trace.lock().unwrap() = Samples {
            explain: true,
            ..Samples::default()
        };
        let reply = f.get(route, "reader");
        assert_eq!(
            reply.status,
            200,
            "{route}: {}",
            String::from_utf8_lossy(&reply.body)
        );
        let samples = trace.lock().unwrap();
        for (index, statement) in samples.statements.iter().enumerate() {
            let local = statement.elapsed.as_secs_f64() * 1000.0;
            let label = format!("{path} {route} #{}", index + 1);
            println!(
                "KEEPER_READ_SQL {label} client_ms={local:.3} sql={}",
                statement
                    .sql
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            if let Some(plan) = &statement.plan {
                print_plan(&label, plan);
            }
        }
    }
}

/// Profile steady reads and the first read after a write at the server settings.
pub(super) fn exercise(f: &mut Fixture) {
    if std::env::var_os("PG_KEEPER_READ_PROFILE").is_none() {
        return;
    }
    seed(f);
    f.configure("reap_interval", serde_json::json!(3600));
    f.start(10.0);
    let trace = observe();
    observe_statements(&trace);
    for route in ROUTES {
        measure(f, &trace, route, "direct", false);
        measure(f, &trace, route, "direct-after-write", true);
    }
    explain(f, &trace, "direct");
}
