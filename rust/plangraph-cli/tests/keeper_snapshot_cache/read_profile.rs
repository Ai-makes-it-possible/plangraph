//! Attribute live-size Keeper requests to individual PostgreSQL statements.
use super::{
    fixture::Fixture,
    read_trace::{observe, observe_statements, Samples, Trace},
    reads::with_legacy,
};
use plangraph_cli::keeper_deployment_schema::{DECISION_ROWS, INSTALL, SNAPSHOT_READ_REVISION};
use pyo3::types::PyAnyMethods;
use std::{collections::BTreeMap, time::Instant};

const ROUTES: [&str; 4] = ["ready", "ready?fmt=json", "show/demo:K2", "show/demo:K3170"];

fn seed(f: &mut Fixture) {
    f.sql(INSTALL);
    f.sql(DECISION_ROWS);
    f.sql(SNAPSHOT_READ_REVISION);
    f.sql(include_str!("live_read_seed.sql"));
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

fn measure(f: &Fixture, trace: &Trace, route: &str, path: &str, write: bool) -> f64 {
    let mut rows = BTreeMap::<&str, Vec<(f64, usize)>>::new();
    for i in 0..25 {
        let priority = 3 + i % 2;
        if write {
            f.mutate(|store, router| {
                store
                    .call_method1("set_priority", (router, "demo:K2", priority))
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
        if write && route == "show/demo:K2" {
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
    let mut total_median = 0.0;
    for (phase, values) in &mut rows {
        // Each SQL statement adds an estimated 1 ms network round trip to its sample.
        values.sort_by(|a, b| (a.0 + a.1 as f64).total_cmp(&(b.0 + b.1 as f64)));
        let ((p50, sql50), (p95, sql95)) = (values[12], values[23]);
        println!(
            "KEEPER_READ_PHASE {path} {route} {phase} n=25 p50_ms={:.3} p50_sql={sql50} p95_ms={:.3} p95_sql={sql95} p50_local_ms={p50:.3} p95_local_ms={p95:.3}",
            p50+sql50 as f64, p95+sql95 as f64
        );
        if *phase == "total" {
            total_median = p50 + sql50 as f64;
        }
    }
    total_median
}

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
        for (index, statement) in trace.lock().unwrap().statements.iter().enumerate() {
            let local = statement.elapsed.as_secs_f64() * 1000.0;
            println!(
                "KEEPER_READ_SQL {path} {route} #{} client_ms={local:.3} sql={}",
                index + 1,
                statement
                    .sql
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            for (line,) in &statement.plan {
                println!("KEEPER_READ_PLAN {path} {route} #{} {line}", index + 1);
            }
        }
    }
}

/// Keep the reviewed SQL on the same data so its server plan is comparable.
fn explain_reviewed(f: &mut Fixture) {
    for (label, sql) in [
        (
            "show/demo:K2",
            "SELECT COALESCE(jsonb_agg(to_jsonb(d)), '[]'::jsonb)::text
             FROM keeper_current_deployment d WHERE key='demo:K2'",
        ),
        (
            "show/demo:K3170",
            "SELECT COALESCE(jsonb_agg(to_jsonb(d)), '[]'::jsonb)::text
             FROM keeper_current_deployment d WHERE key='demo:K3170'",
        ),
        (
            "ready/requirements",
            "SELECT COALESCE(jsonb_agg(jsonb_build_array(e.src,e.dst)), '[]'::jsonb)::text
             FROM keeper_deployed_edges r JOIN edges e USING (src,dst) WHERE TRUE
             AND NOT EXISTS (SELECT 1 FROM keeper_current_deployment d
                             WHERE d.key=e.dst AND d.disposition='deployed')",
        ),
        (
            "ready/complete",
            "SELECT jsonb_build_object('done',total-deployed,
                 'deployed',deployed,'completed',total)::text
             FROM (SELECT count(*) total, count(*) FILTER (WHERE d.disposition='deployed') deployed
                   FROM items i LEFT JOIN keeper_current_deployment d USING (key)
                   WHERE i.state='done') counts",
        ),
    ] {
        println!(
            "KEEPER_READ_SQL reviewed {label} sql={}",
            sql.split_whitespace().collect::<Vec<_>>().join(" ")
        );
        let plan =
            f.db.query(&format!("EXPLAIN (ANALYZE, BUFFERS) {sql}"), &[])
                .unwrap();
        for row in plan {
            println!(
                "KEEPER_READ_PLAN reviewed {label} {}",
                row.get::<_, String>(0)
            );
        }
    }
}

pub(super) fn exercise(f: &mut Fixture) {
    if std::env::var_os("PG_KEEPER_READ_PROFILE").is_none() {
        return;
    }
    seed(f);
    f.configure("reap_interval", serde_json::json!(3600));
    f.start(10.0);
    let trace = observe();
    observe_statements(&trace);
    let sample = |path, write| ROUTES.map(|route| measure(f, &trace, route, path, write));
    with_legacy(f, || sample("direct", false));
    assert_eq!(f.get("snapshot", "reader").status, 200);
    sample("finished", false);
    with_legacy(f, || explain(f, &trace, "direct"));
    explain(f, &trace, "finished");
    let direct = with_legacy(f, || sample("direct-after-write", true));
    let missed = sample("miss-after-write", true);
    for ((route, direct_p50), missed_p50) in ROUTES.into_iter().zip(direct).zip(missed) {
        assert!(
            missed_p50 <= 1.5 * direct_p50,
            "{route} after a write: miss p50 {missed_p50:.3} ms, direct p50 {direct_p50:.3} ms"
        );
    }
    explain_reviewed(f);
}
