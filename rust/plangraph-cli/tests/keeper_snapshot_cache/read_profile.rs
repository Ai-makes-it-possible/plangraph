//! Attribute live-size Keeper requests to individual PostgreSQL statements.
use super::{
    fixture::Fixture,
    read_trace::{observe, observe_statements, Samples, Trace, EXPLAIN},
    reads::with_legacy,
};
use plangraph_cli::keeper_deployment_schema::{DECISION_ROWS, INSTALL, SNAPSHOT_READ_REVISION};
use postgres::SimpleQueryMessage;
use pyo3::types::PyAnyMethods;
use serde_json::Value;
use std::{collections::BTreeMap, time::Instant};

const OPEN_SHOW: &str = "show/demo:K3170";
const ROUTES: [&str; 4] = ["ready", "ready?fmt=json", "show/demo:K2", OPEN_SHOW];

/// Load the same inspected data for both JIT settings.
fn seed(f: &mut Fixture) {
    // The seed's large INSERT plans can cross the threshold even when reads do not.
    f.sql("SET jit = off");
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
    f.sql("RESET jit");
}

/// Attribute one read path's timings to each phase with plans kept out of the samples.
fn measure(
    f: &Fixture,
    trace: &Trace,
    route: &str,
    path: &str,
    write: bool,
    server_jit: bool,
) -> f64 {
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
        *trace.lock().unwrap() = Samples {
            server_jit,
            ..Samples::default()
        };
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

/// Print the planner estimate and measured compilation cost beside the plan.
fn print_plan(label: &str, plan: &Value) {
    let root = &plan[0];
    let cost = root["Plan"]["Total Cost"]
        .as_f64()
        .expect("EXPLAIN total cost");
    let jit = root["JIT"].is_object();
    let jit_ms = root["JIT"]["Timing"]["Total"].as_f64().unwrap_or_default();
    let execution_ms = root["Execution Time"]
        .as_f64()
        .expect("EXPLAIN execution time");
    println!(
        "KEEPER_READ_PLAN {label} total_cost={cost:.2} jit={jit} jit_ms={jit_ms:.3} execution_ms={execution_ms:.3} plan={root}"
    );
}

/// Record the request's actual SQL in a separate EXPLAIN request for this mode.
fn explain(f: &Fixture, trace: &Trace, path: &str, server_jit: bool) {
    for route in ROUTES {
        *trace.lock().unwrap() = Samples {
            explain: true,
            server_jit,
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
        let setup = if server_jit {
            "SET jit TO DEFAULT"
        } else {
            "SET jit = off"
        };
        assert!(
            samples
                .statements
                .iter()
                .any(|statement| statement.sql.ends_with(setup)),
            "{path} {route}: session setup did not run"
        );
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

/// Keep the reviewed SQL on the same data so its server plan is comparable.
fn explain_reviewed(f: &mut Fixture, mode: &str) {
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
            "KEEPER_READ_SQL {mode}/reviewed {label} sql={}",
            sql.split_whitespace().collect::<Vec<_>>().join(" ")
        );
        let row =
            f.db.simple_query(&format!("{EXPLAIN} {sql}"))
                .unwrap()
                .into_iter()
                .find_map(|message| match message {
                    SimpleQueryMessage::Row(row) => Some(row),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no EXPLAIN row for {label}"));
        print_plan(
            &format!("{mode}/reviewed {label}"),
            &serde_json::from_str(row.get(0).expect("EXPLAIN JSON")).unwrap(),
        );
    }
}

/// Check the provider before executing a read that may ask PostgreSQL to compile.
fn server_jit_usable(f: &mut Fixture) -> bool {
    let setting: String = f.db.query_one("SHOW jit", &[]).unwrap().get(0);
    println!("KEEPER_READ_JIT server={setting}");
    if setting == "off" {
        return true;
    }
    match f.db.query_one("SELECT pg_jit_available()", &[]) {
        Ok(row) if row.get(0) => return true,
        Ok(_) => {}
        Err(error) if error.code().is_some_and(|code| code.code() == "58P01") => {}
        Err(error) => panic!("check PostgreSQL JIT provider: {error:?}"),
    }
    println!("jit library missing");
    false
}

/// Sample the direct, finished, and post-write paths at one JIT setting.
fn profile(f: &mut Fixture, trace: &Trace, mode: &str, server_jit: bool) {
    let sample = |path, write| {
        let path = format!("{mode}/{path}");
        ROUTES.map(|route| measure(f, trace, route, &path, write, server_jit))
    };
    // Finish the head left by the previous mode before measuring cache hits.
    *trace.lock().unwrap() = Samples::default();
    assert_eq!(f.get("snapshot", "reader").status, 200);
    with_legacy(f, || sample("direct", false));
    sample("finished", false);
    with_legacy(f, || {
        explain(f, trace, &format!("{mode}/direct"), server_jit)
    });
    explain(f, trace, &format!("{mode}/finished"), server_jit);
    let direct = with_legacy(f, || sample("direct-after-write", true));
    let missed = sample("miss-after-write", true);
    for ((route, direct_p50), missed_p50) in ROUTES.into_iter().zip(direct).zip(missed) {
        assert!(
            missed_p50 <= 1.5 * direct_p50,
            "{route} after a write: miss p50 {missed_p50:.3} ms, direct p50 {direct_p50:.3} ms"
        );
    }
    explain_reviewed(f, mode);
}

/// Keep the input and routes constant across server-default and production JIT settings.
pub(super) fn exercise(f: &mut Fixture) {
    if std::env::var_os("PG_KEEPER_READ_PROFILE").is_none() {
        return;
    }
    seed(f);
    let server_jit_usable = server_jit_usable(f);
    f.configure("reap_interval", serde_json::json!(3600));
    f.start(10.0);
    let trace = observe();
    observe_statements(&trace);
    if server_jit_usable {
        profile(f, &trace, "jit=server", true);
    }
    f.sql("SET jit = off");
    profile(f, &trace, "jit=off", false);
}
