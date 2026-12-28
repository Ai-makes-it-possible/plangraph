//! Query budgets, legacy response parity, and an opt-in live-size phase measurement.
use super::{
    fixture::{publish, run, Fixture, Reply},
    read_trace::{observe, Samples, Trace},
};
use pyo3::prelude::*;
use serde_json::json;
use std::{collections::BTreeMap, thread, time::Instant};

#[path = "../keeper_merge_refresh/prerequisites/fixture.rs"]
mod spec_fixture;

const KINDS: usize = 7;
const STATES: usize = 11;

/// Seed all supported kinds and states with dependency and evidence history.
fn seed(f: &mut Fixture, size: usize) {
    let decisions = (1..=(size / 12).max(1))
        .map(|id| format!("| D-{id} | fixture | Fixture decision for demo:K{id}. |\n"))
        .collect::<String>();
    std::fs::write(f.root.path().join("decisions.md"), decisions).unwrap();
    f.sql(&format!(
        "INSERT INTO items(key,project,id,kind,state,title,description,done_criteria,note,owner,priority,epoch,round,operator,estimate_h)
         SELECT 'demo:K'||i,'demo','K'||i,
          (ARRAY['lane','gate','goal','question','decision','operator_task','loop'])[1+(i-1)%7],
          CASE WHEN ((i-1)/7)%11=5 THEN 'open' ELSE
          (ARRAY['open','ready','claimed','in_review','done','cancelled','running','needs_input','waiting','failed','parked'])[1+((i-1)/7)%11] END,
          'Card '||i, repeat('Scope and premise D-1 for the fixture. ',45),
          repeat('Verify the outcome with a review. ',20),repeat('Working note. ',15),
          CASE WHEN i%2=0 THEN 'reader' ELSE 'tester' END,i%10,1,2,
          CASE WHEN i%9=0 THEN 1 ELSE 0 END,1+i%6
         FROM generate_series(1,{size}) i;
         INSERT INTO edges(src,dst)
         SELECT 'demo:K'||i,'demo:K'||d FROM generate_series(30,{size}) i
         CROSS JOIN LATERAL unnest(ARRAY[i-1,1+(i-1)/3]) d WHERE i%3<>0;
         INSERT INTO decisions(id,ts,actor,kind,text)
         SELECT 'D-'||i,'2023-11-14T00:00:00Z','router','operator','Fixture decision '||i
         FROM generate_series(1, GREATEST(1,{size}/12)) i;
         INSERT INTO evidence(key,epoch,kind,ref,verified,detail,at)
         SELECT 'demo:K'||i,1,'decision','{{\"id\":\"D-1\"}}',1,'Fixture detail','2023-11-14T00:00:00Z'
         FROM generate_series(1,{size},5) i;
         INSERT INTO events(seq,key,ts,actor,type,payload,hash)
         SELECT step*{size}+i,'demo:K'||i,'2023-11-14T00:00:00Z','router',
          (ARRAY['item_created','submitted','review_verdict','incident_appended','cancelled'])[1+step],
          CASE step WHEN 0 THEN json_build_object('description',repeat('Scope and premise D-1 for the fixture. ',45))::text
           WHEN 2 THEN '{{\"epoch\":1,\"round\":2,\"reviewer\":\"reviewer\",\"family\":\"teamC\"}}'
           WHEN 3 THEN '{{\"text\":\"Fixture incident\"}}'
           WHEN 4 THEN '{{\"reason\":\"Fixture cancellation\"}}' ELSE '{{}}' END,
          'fixture-'||(step*{size}+i)
         FROM generate_series(0,4) step CROSS JOIN generate_series(1,{size}) i
         WHERE step=0 OR step=1 AND i%2=0 OR step=2 AND i%3=0 OR step=3 AND i%8=0
            OR step=4 AND ((i-1)/7)%11=5;
         INSERT INTO events(seq,key,ts,actor,type,hash)
         SELECT 5*{size}+i,'demo:K'||i,'2023-11-14T00:00:00Z','reviewer','review_passed','fixture-done-'||i
         FROM generate_series(1,{size}) i WHERE ((i-1)/7)%11=4 AND i%2=0;
         INSERT INTO attempts(id,key,n,exit_class,harness,model,tokens_in,tokens_out,cost)
         SELECT i,'demo:K'||i,1,'ok','fixture','fixture-model',1200,200,0.01
         FROM generate_series(1,{size},5) i;
         UPDATE items SET corrects='demo:K29',fixes='demo:K30' WHERE key='demo:K1';
         UPDATE items SET state='cancelled' WHERE ((substring(id from 2)::int-1)/7)%11=5;
         INSERT INTO aliases(old_key,new_key) VALUES ('demo:OLD','demo:K1');
         ANALYZE items; ANALYZE edges; ANALYZE events; ANALYZE evidence; ANALYZE attempts;"
    ));
}

/// Run requests with the original dispatch method in this isolated interpreter.
fn with_legacy<T>(f: &Fixture, run: impl FnOnce() -> T) -> T {
    let installed = Python::attach(|py| -> PyResult<_> {
        let handler = py
            .import("plangraph.keeper.api")?
            .getattr("KeeperHandler")?;
        let installed = handler.getattr("__dict__")?.get_item("_read")?.unbind();
        handler.setattr("_read", f.legacy_read.bind(py))?;
        Ok(installed)
    })
    .unwrap();
    let result = run();
    Python::attach(|py| {
        py.import("plangraph.keeper.api")
            .unwrap()
            .getattr("KeeperHandler")
            .unwrap()
            .setattr("_read", installed.bind(py))
            .unwrap();
    });
    result
}

/// Count reads apart from audit inserts and transaction control.
fn read_count(trace: &Trace) -> usize {
    trace
        .lock()
        .unwrap()
        .queries
        .iter()
        .filter(|sql| {
            !matches!(
                sql.split_once(' ').map(|(verb, _)| verb),
                Some("INSERT" | "SAVEPOINT" | "RELEASE" | "ROLLBACK")
            )
        })
        .count()
}

/// Check both negotiated formats through the original HTTP representation.
fn assert_same(route: &str, actual: &Reply, expected: &Reply) {
    assert_eq!(
        (actual.status, &actual.mime),
        (expected.status, &expected.mime),
        "{route}"
    );
    if actual.mime.starts_with("application/json") {
        assert_eq!(actual.json(), expected.json(), "{route}");
    } else {
        assert_eq!(actual.body, expected.body, "{route}");
    }
}

case!(keeper_read_queries_on_a_finished_head, |f| {
    f.sql(plangraph_cli::keeper_deployment_schema::INSTALL);
    f.sql(plangraph_cli::keeper_deployment_schema::SNAPSHOT_READ_REVISION);
    seed(f, KINDS * STATES);
    let specs = spec_fixture::repo();
    spec_fixture::scaffold(specs.path(), "demo:K8");
    spec_fixture::govern(specs.path(), "K8", &["demo:K29"], &[], false);
    spec_fixture::git(specs.path(), &["add", "docs"]);
    spec_fixture::git(specs.path(), &["commit", "-qm", "ready prerequisite"]);
    f.configure(
        "repos",
        json!({"demo":{"path":specs.path(),"ref":"refs/heads/main"}}),
    );
    f.sql(
        "INSERT INTO edges(src,dst) VALUES ('demo:K1','demo:K15');
           UPDATE items SET state='open', design_ref='docs/specs/K8.md' WHERE key='demo:K8'",
    );
    f.configure("reap_interval", serde_json::json!(120));
    f.start(10.0);
    let trace = observe();
    assert_eq!(f.get("snapshot", "reader").status, 200);
    let captures = f.probes.captures.count();
    for (route, max_read_queries) in [("ready?fmt=json", 9), ("show/demo:K1", 10)] {
        *trace.lock().unwrap() = Samples::default();
        let reply = f.get(route, "reader");
        assert_eq!(reply.status, 200);
        if route.starts_with("ready") {
            assert_eq!(
                reply.json()["spec_blocked"],
                json!([{
                    "key":"demo:K8",
                    "reasons":[{"code":"missing_edge","prerequisite":"demo:K29","state":"done"}]
                }])
            );
        }
        let reads = read_count(&trace);
        let samples = trace.lock().unwrap();
        assert_eq!(
            samples
                .queries
                .iter()
                .filter(|sql| sql.contains("SAVEPOINT"))
                .count(),
            2,
            "{route}: {:?}",
            samples.queries
        );
        assert!(
            reads <= max_read_queries,
            "{route}: {reads} reads: {:?}",
            samples.queries
        );
        assert!(
            !samples
                .queries
                .iter()
                .any(|sql| sql.contains("clock_events")
                    || sql.contains("GROUP BY state")
                    || sql.contains("MAX(seq) AS m")
                    || sql.contains("WITH adjacent")
                    || sql == "SELECT key, state FROM items"
                    || sql.contains("hashtextextended")
                    || sql.contains(
                        "FROM keeper_deployed_edges r JOIN edges e USING (src,dst) WHERE TRUE"
                    ) && !sql.contains("AND e.src=")),
            "{route} used a graph-wide query: {:?}",
            samples.queries
        );
    }
    assert_eq!(f.probes.captures.count(), captures);
    f.mutate(|store, router| {
        store
            .call_method1("set_priority", (router, "demo:K2", 3))
            .map(drop)
    });
    f.sql("INSERT INTO keeper_deployment(key,epoch,close_seq,disposition) VALUES ('demo:K29',1,0,'deployed')");
    thread::scope(|threads| {
        let gate = f.probes.captures.pause();
        let server = f.server_ref();
        let build = threads.spawn(move || publish(&server).unwrap());
        gate.reached();
        // The build stays paused until both formats of both verbs have answered.
        for route in [
            "ready?fmt=json",
            "show/demo:K2?fmt=json",
            "ready",
            "show/demo:K2",
        ] {
            let (expected, legacy_reads) = with_legacy(f, || {
                // Prime the direct graph cache so both samples have the same inputs.
                assert_eq!(f.get(route, "reader").status, 200);
                *trace.lock().unwrap() = Samples::default();
                let response = f.get(route, "reader");
                (response, read_count(&trace))
            });
            *trace.lock().unwrap() = Samples::default();
            let actual = f.get(route, "reader");
            assert_eq!(actual.status, 200, "{route} waited for a snapshot");
            assert_same(route, &actual, &expected);
            if route == "ready?fmt=json" {
                assert_eq!(actual.json()["effective_counts"]["deployed"], 1);
            } else if route == "show/demo:K2?fmt=json" {
                assert_eq!(actual.json()["priority"], 3);
            }
            let reads = read_count(&trace);
            assert!(
                (legacy_reads..=legacy_reads + 3).contains(&reads),
                "{route}: {reads} reads, legacy {legacy_reads}: {:?}",
                trace.lock().unwrap().queries
            );
        }
        assert!(!build.is_finished());
        drop(gate);
        build.join().unwrap();
    });
    assert_eq!(f.probes.captures.count(), captures + 1);
    assert_eq!(
        f.get("ready?fmt=json", "reader").json()["effective_counts"]["deployed"],
        1
    );
    f.sql(r#"INSERT INTO landing_trains(repo,pr,base,head,manifest)
        VALUES ('fixture',1,'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb','{"parts":[{"pr":2,"head":"cccccccccccccccccccccccccccccccccccccccc","review_runs":{"demo:K15":"fixture-review"}}]}')"#);
    let ready = f.get("ready?fmt=json&all=1", "reader").json();
    assert!(["items", "in_progress", "needs_reconcile", "unknown"]
        .iter()
        .any(|group| {
            ready[group].as_array().unwrap().iter().any(|row| {
                row["key"] == "demo:K1"
                    && row["base_sha"] == "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            })
        }));
    assert_eq!(f.probes.captures.count(), captures + 1);
    f.publish().unwrap();
    assert_eq!(f.get("ready?fmt=json&all=1", "reader").json(), ready);
    assert_eq!(f.probes.captures.count(), captures + 2);
});

case!(keeper_read_answers_match_the_old_path, |f| {
    f.sql(plangraph_cli::keeper_deployment_schema::INSTALL);
    f.sql(plangraph_cli::keeper_deployment_schema::SNAPSHOT_READ_REVISION);
    seed(f, KINDS * STATES);
    f.sql(
        "UPDATE items SET note='' WHERE key='demo:K2';
           UPDATE items SET note=NULL WHERE key='demo:K3'",
    );
    f.configure("reap_interval", serde_json::json!(120));
    f.start(10.0);
    assert_eq!(f.get("snapshot", "reader").status, 200);
    let routes = (1..=KINDS * STATES)
        .map(|i| format!("show/demo:K{i}"))
        .chain(["show/demo:OLD".into(), "show/demo:MISSING".into()])
        .flat_map(|route| {
            [
                format!("{route}?fmt=json"),
                route.clone(),
                format!("{route}?brief=1"),
                format!("{route}?brief=1&fmt=json"),
            ]
        })
        .chain(
            [
                "ready",
                "ready?fmt=json",
                "ready?all=1&agent=1",
                "ready?fmt=json&project=demo&mine=true&include_merged=1",
                "ready?project=other&n=1",
                "ready?n=invalid",
            ]
            .map(str::to_owned),
        )
        .collect::<Vec<_>>();
    let baseline = with_legacy(f, || {
        for (key, note) in [("K2", json!("")), ("K3", json!(null))] {
            let reply = f.get(&format!("show/demo:{key}?fmt=json"), "reader");
            assert_eq!(reply.json().get("note"), Some(&note));
        }
        routes
            .iter()
            .map(|route| f.get(route, "reader"))
            .collect::<Vec<_>>()
    });
    let trace = observe();
    for (route, expected) in routes.iter().zip(baseline) {
        *trace.lock().unwrap() = Samples::default();
        assert_same(route, &f.get(route, "reader"), &expected);
        if route == "show/demo:K2?fmt=json" {
            assert!(!trace
                .lock()
                .unwrap()
                .queries
                .iter()
                .any(|sql| sql.contains("WITH adjacent")));
        }
    }
});

case!(keeper_read_phase_fixture, |f| {
    if std::env::var_os("PG_KEEPER_READ_PROFILE").is_some() {
        seed(f, 6000);
        f.sql(plangraph_cli::keeper_deployment_schema::INSTALL);
        f.sql(plangraph_cli::keeper_deployment_schema::SNAPSHOT_READ_REVISION);
        f.configure("reap_interval", serde_json::json!(3600));
        f.start(10.0);
        let trace = observe();
        let priority = std::cell::Cell::new(2);
        let sample = |path: &str, write: bool| {
            ["ready", "show/demo:K2"].map(|route| {
                let mut rows = BTreeMap::<_, Vec<f64>>::new();
                for _ in 0..25 {
                    *trace.lock().unwrap() = Samples::default();
                    if write {
                        priority.set(if priority.get() == 3 { 4 } else { 3 });
                        f.mutate(|store, router| {
                            store
                                .call_method1("set_priority", (router, "demo:K2", priority.get()))
                                .map(drop)
                        });
                    }
                    let captures = f.probes.captures.count();
                    let started = Instant::now();
                    let reply = f.get(route, "reader");
                    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
                    assert_eq!(reply.status, 200);
                    assert_eq!(f.probes.captures.count(), captures, "{path} {route}");
                    if write && route.starts_with("show") {
                        assert!(String::from_utf8_lossy(&reply.body)
                            .contains(&format!("prio {} |", priority.get())));
                    }
                    let samples = trace.lock().unwrap();
                    rows.entry("total").or_default().push(elapsed);
                    rows.entry("to_dispatch")
                        .or_default()
                        .push(samples.dispatch.unwrap().as_secs_f64() * 1000.0);
                    rows.entry("sql_count")
                        .or_default()
                        .push(samples.queries.len() as f64);
                    for phase in [
                        "connection",
                        "authentication",
                        "graph_load",
                        "key_load",
                        "queries",
                        "compute",
                        "context",
                        "text",
                        "audit_write",
                    ] {
                        rows.entry(phase).or_default().push(
                            samples
                                .phases
                                .get(phase)
                                .copied()
                                .unwrap_or_default()
                                .as_secs_f64()
                                * 1000.0,
                        );
                    }
                }
                for (phase, values) in &mut rows {
                    values.sort_by(f64::total_cmp);
                    println!(
                        "KEEPER_READ_PHASE {path} {route} {phase} n=25 p50={:.3} p95={:.3}",
                        values[12], values[23]
                    );
                }
                (route, rows["total"][12])
            })
        };
        with_legacy(f, || sample("legacy", false));
        assert_eq!(f.get("snapshot", "reader").status, 200);
        sample("native", false);
        // Direct store commits leave the fixture in control of snapshot publication.
        let legacy = with_legacy(f, || sample("legacy-after-write", true));
        let native = sample("native-after-write", true);
        for ((route, legacy_p50), (_, native_p50)) in legacy.into_iter().zip(native) {
            assert!(
                native_p50 <= 1.5 * legacy_p50,
                "{route} after a write: native p50 {native_p50:.3} ms, legacy p50 {legacy_p50:.3} ms"
            );
        }
    }
});
