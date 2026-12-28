//! Query budgets, legacy response parity, and an opt-in live-size phase measurement.
use super::fixture::{run, Fixture};
use pyo3::{prelude::*, types::PyCFunction};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const KINDS: usize = 7;
const STATES: usize = 11;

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

#[derive(Default)]
struct Samples {
    phases: BTreeMap<&'static str, Duration>,
    queries: Vec<String>,
    dispatch: Option<Duration>,
}

type Trace = Arc<Mutex<Samples>>;

thread_local! {
    static REQUEST_START: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Time Python seams, including dispatch after native snapshot resolution.
fn watch(
    owner: &Bound<'_, PyAny>,
    method: &str,
    phase: &'static str,
    descriptor: bool,
    trace: &Trace,
) -> PyResult<()> {
    let py = owner.py();
    let original = owner.getattr(method)?.unbind();
    let trace = Arc::clone(trace);
    let wrap = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let request_start = REQUEST_START.get();
        let started = Instant::now();
        if phase != "request" && request_start.is_none() {
            return original
                .bind(args.py())
                .call(args, kwargs)
                .map(Bound::unbind);
        }
        if phase == "request" {
            REQUEST_START.set(Some(started));
        } else if phase == "dispatch" {
            trace.lock().unwrap().dispatch = request_start.map(|start| started - start);
        }
        let query = if phase == "queries" {
            Some(args.get_item(1)?.extract::<String>()?)
        } else {
            None
        };
        let result = original.bind(args.py()).call(args, kwargs);
        if phase == "request" {
            REQUEST_START.set(None);
        }
        let mut samples = trace.lock().unwrap();
        *samples.phases.entry(phase).or_default() += started.elapsed();
        if let Some(query) = query {
            samples.queries.push(query);
        }
        result.map(Bound::unbind)
    })?;
    if descriptor {
        let bound = py
            .import("functools")?
            .call_method1("partialmethod", (wrap,))?;
        owner.setattr(method, bound)
    } else {
        owner.setattr(method, wrap)
    }
}

/// Install the phase probes in this fixture's isolated interpreter.
fn observe() -> Trace {
    let trace = Trace::default();
    Python::attach(|py| -> PyResult<()> {
        let handler = py
            .import("plangraph.keeper.api")?
            .getattr("KeeperHandler")?;
        watch(&handler, "_request", "request", true, &trace)?;
        let postgres = py.import("plangraph.keeper.db_pg")?;
        watch(postgres.as_any(), "_connect", "connection", false, &trace)?;
        watch(
            &postgres.getattr("PgConnection")?,
            "execute",
            "queries",
            true,
            &trace,
        )?;
        let auth = py.import("plangraph.keeper.auth")?;
        watch(
            auth.as_any(),
            "authenticate",
            "authentication",
            false,
            &trace,
        )?;
        let store = py.import("plangraph.keeper.store")?.getattr("Store")?;
        for (name, phase) in [
            ("ready", "dispatch"),
            ("_check_principal", "authentication"),
            ("_all_items", "graph_load"),
            ("_item", "key_load"),
            ("_ready_items", "compute"),
            ("_task_context", "context"),
            ("_show", "compute"),
            ("_brief", "compute"),
            ("_audit", "audit_write"),
        ] {
            watch(&store, name, phase, true, &trace)?;
        }
        let fmt = py.import("plangraph.keeper.fmt")?;
        for name in ["ready_text", "show_text"] {
            watch(fmt.as_any(), name, "text", false, &trace)?;
        }
        let brief = py.import("plangraph.keeper.brief")?;
        watch(brief.as_any(), "show", "dispatch", false, &trace)?;
        watch(brief.as_any(), "brief_text", "text", false, &trace)?;
        Ok(())
    })
    .unwrap();
    trace
}

case!(keeper_read_queries_on_a_finished_head, |f| {
    f.sql(plangraph_cli::keeper_deployment_schema::INSTALL);
    f.sql(plangraph_cli::keeper_deployment_schema::SNAPSHOT_READ_REVISION);
    seed(f, KINDS * STATES);
    f.sql("INSERT INTO edges(src,dst) VALUES ('demo:K1','demo:K15')");
    f.configure("reap_interval", serde_json::json!(120));
    f.start(10.0);
    let trace = observe();
    assert_eq!(f.get("snapshot", "reader").status, 200);
    let captures = f.probes.captures.count();
    for (route, max_read_queries) in [("ready?fmt=json", 6), ("show/demo:K1", 10)] {
        *trace.lock().unwrap() = Samples::default();
        assert_eq!(f.get(route, "reader").status, 200);
        let samples = trace.lock().unwrap();
        let reads = samples
            .queries
            .iter()
            .filter(|sql| !sql.starts_with("INSERT"))
            .count();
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
    let endpoint = f.endpoint.clone();
    let token = f.token("reader");
    std::thread::scope(|threads| {
        let ready = threads.spawn(|| super::fixture::http(&endpoint, "ready?fmt=json", &token));
        let show = super::fixture::http(&endpoint, "show/demo:K2?fmt=json", &token);
        assert_eq!(show.json()["priority"], 3);
        assert_eq!(ready.join().unwrap().status, 200);
    });
    assert_eq!(f.probes.captures.count(), captures + 1);
    f.sql("INSERT INTO keeper_deployment(key,epoch,close_seq,disposition) VALUES ('demo:K29',1,0,'deployed')");
    assert_eq!(
        f.get("ready?fmt=json", "reader").json()["effective_counts"]["deployed"],
        1
    );
    assert_eq!(f.probes.captures.count(), captures + 2);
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
    assert_eq!(f.probes.captures.count(), captures + 3);
});

case!(keeper_read_answers_match_the_old_path, |f| {
    seed(f, KINDS * STATES);
    f.configure("reap_interval", serde_json::json!(120));
    f.start(10.0);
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
        routes
            .iter()
            .map(|route| f.get(route, "reader"))
            .collect::<Vec<_>>()
    });
    for (route, expected) in routes.iter().zip(baseline) {
        let actual = f.get(route, "reader");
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
            for route in ["ready", "show/demo:K2"] {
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
                    if path == "native-after-write" {
                        assert_eq!(f.probes.captures.count(), captures + 1, "{route}");
                    }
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
                for (phase, mut values) in rows {
                    values.sort_by(f64::total_cmp);
                    println!(
                        "KEEPER_READ_PHASE {path} {route} {phase} n=25 p50={:.3} p95={:.3}",
                        values[12], values[23]
                    );
                }
            }
        };
        with_legacy(f, || sample("legacy", false));
        assert_eq!(f.get("snapshot", "reader").status, 200);
        sample("native", false);
        with_legacy(f, || sample("legacy-after-write", true));
        sample("native-after-write", true);
    }
});
