//! Deployment rows in cached snapshots: freshness, parity with the fresh reader, old schema.
use super::{
    fixture::{publish, run, Fixture},
    hooks::{until, Hook},
};
use plangraph_cli::keeper_deployment_schema::INSTALL;
use postgres::{Client, NoTls};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    thread,
};

case!(
    /// Two overlapping updates whose transaction ids sum to the old ones start a new generation.
    keeper_snapshot_cache_follows_updates_with_equal_id_sums,
    |f| {
        finished_task(f);
        f.sql(INSTALL);
        f.sql("INSERT INTO keeper_deployment (key,epoch,close_seq,disposition) VALUES ('demo:SECOND',0,1,'unknown')");
        let [first, second, third, fourth] = &mut paired_writers(f);
        let task_row = "UPDATE keeper_deployment SET disposition=";
        let commit = |writer: &mut Client, sql: String| {
            writer.batch_execute(&format!("{sql}; COMMIT")).unwrap();
        };
        commit(first, format!("{task_row}'pending' WHERE key='demo:TASK'"));
        commit(
            fourth,
            format!("{task_row}'pending' WHERE key='demo:SECOND'"),
        );
        let old = same_as_fresh(f);
        assert_eq!(task(&old)["deployment"]["disposition"], "pending");
        commit(
            second,
            format!("{task_row}'deployed' WHERE key='demo:TASK'"),
        );
        commit(
            third,
            format!("{task_row}'deployed' WHERE key='demo:SECOND'"),
        );
        let new = same_as_fresh(f);
        assert_eq!(task(&new)["effective_state"], "deployed");
    }
);

case!(
    /// A reader session lost at the deployment lookup stays a 503 and the next read succeeds.
    keeper_snapshot_cache_reports_a_lost_deployment_read,
    |f| {
        finished_task(f);
        f.sql(INSTALL);
        let armed = Arc::new(AtomicBool::new(false));
        Python::attach(|py| lose_session_at(py, "FROM keeper_deployment", Arc::clone(&armed)))
            .unwrap();
        armed.store(true, Relaxed);
        let lost = f.get("snapshot", "reader");
        assert!(!armed.load(Relaxed), "the lookup did not run");
        assert_eq!(lost.status, 503, "{}", String::from_utf8_lossy(&lost.body));
        assert_eq!(lost.json()["error"], "unavailable");
        assert_eq!(f.get("snapshot", "reader").status, 200);
    }
);

case!(
    /// A reader lost during a synchronous file write fails that write only; the next publishes.
    keeper_snapshot_cache_retries_a_file_write_after_a_lost_reader,
    |f| {
        f.start(0.0);
        f.seed(false);
        f.sql("UPDATE items SET state='done' WHERE key='demo:TASK'");
        f.sql(INSTALL);
        let armed = Arc::new(AtomicBool::new(false));
        Python::attach(|py| lose_session_at(py, "FROM keeper_deployment", Arc::clone(&armed)))
            .unwrap();
        f.sql("UPDATE keeper_deployment SET disposition='deployed' WHERE key='demo:TASK'");
        armed.store(true, Relaxed);
        // The reaper writes the file itself when its reap revision moves.
        f.server(|server| server.getattr("store")?.setattr("_reap_revision", 1000));
        let fatal = |f: &Fixture| {
            f.server(|server| server.getattr("fatal_reason")?.extract::<Option<String>>())
        };
        // The startup file predates the items.
        let published = |f: &Fixture| {
            let file: Value = serde_json::from_slice(&f.pair().0).unwrap();
            file["items"].as_array().unwrap().iter().any(|item| {
                item["key"] == "demo:TASK" && item["deployment"]["disposition"] == "deployed"
            })
        };
        until(|| (!armed.load(Relaxed) && (published(f) || fatal(f).is_some())).then_some(()));
        assert_eq!(fatal(f), None, "a lost reader session shut Keeper down");
        assert!(f
            .journal
            .text()
            .contains("snapshot_file_timing outcome=error"));
        f.verify().unwrap();
        assert_eq!(f.get("snapshot", "reader").status, 200);
        assert_eq!(f.stop(), Some(0));
    }
);

case!(
    /// A delayed file writer neither replaces newer deployment rows nor drops its later read.
    keeper_snapshot_cache_orders_writers_by_their_ticket,
    |f| {
        finished_task(f);
        f.sql(INSTALL);
        f.server(|server| server.call_method0("stop_reaper").map(drop));
        let set = |f: &mut Fixture, value: &str| {
            f.sql(&format!(
                "UPDATE keeper_deployment SET disposition='{value}' WHERE key='demo:TASK'"
            ));
        };
        let writer = |f: &Fixture| {
            let server = f.server_ref();
            thread::spawn(move || publish(&server).unwrap())
        };

        // Delayed between its read and its publication.
        set(f, "pending");
        let gate = f.probes.publishes.pause();
        let delayed = writer(f);
        gate.reached();
        set(f, "deployed");
        f.publish().unwrap();
        let newer = f.pair();
        drop(gate);
        delayed.join().unwrap();
        assert_eq!(f.pair(), newer, "an older ticket replaced newer rows");

        // Delayed between its ticket and its read.
        let reads = Arc::new(Hook::default());
        f.server(|server| reads.install(server, "read_store"));
        let arrivals = Arc::new(AtomicUsize::new(0));
        f.server(|server| count_capture_arrivals(server, Arc::clone(&arrivals)));
        let gate = reads.pause();
        let first = writer(f);
        gate.reached();
        let second = writer(f);
        // Either it now waits for the capture lock, or nothing held it back and it has published.
        until(|| (arrivals.load(Relaxed) == 2 || second.is_finished()).then_some(()));
        set(f, "pending");
        drop(gate);
        first.join().unwrap();
        second.join().unwrap();
        let file: Value = serde_json::from_slice(&f.pair().0).unwrap();
        assert_eq!(task(&file)["deployment"]["disposition"], "pending");
        f.verify().unwrap();
    }
);

/// Open four transactions whose ids pair up: first plus fourth equals second plus third.
fn paired_writers(f: &Fixture) -> [Client; 4] {
    let dsn = pg_worker_core::test_postgres::authorized_dsn().unwrap();
    for _ in 0..100 {
        let mut writers = [(); 4].map(|()| {
            let mut writer = Client::connect(&dsn, NoTls).unwrap();
            writer
                .batch_execute(&format!("SET search_path TO {}; BEGIN", f.schema))
                .unwrap();
            writer
        });
        let ids = writers.each_mut().map(|writer| {
            let row = writer.query_one("SELECT pg_current_xact_id()::text", &[]);
            row.unwrap().get::<_, String>(0).parse::<u64>().unwrap()
        });
        if ids[0] + ids[3] == ids[1] + ids[2] {
            return writers;
        }
    }
    panic!("other sessions kept taking transaction ids");
}

/// Count every writer that reaches the publication's capture lock, then take the real lock.
fn count_capture_arrivals(server: &Bound<'_, PyAny>, arrivals: Arc<AtomicUsize>) -> PyResult<()> {
    let py = server.py();
    let publication = server.getattr("snapshot_publication")?;
    let lock = publication.getattr("capture")?.unbind();
    let held = lock.clone_ref(py);
    let enter = PyCFunction::new_closure(py, None, None, move |args, _| {
        arrivals.fetch_add(1, Relaxed);
        lock.bind(args.py()).call_method0("acquire").map(drop)
    })?;
    let exit = PyCFunction::new_closure(py, None, None, move |args, _| {
        held.bind(args.py()).call_method0("release").map(drop)
    })?;
    let methods = PyDict::new(py);
    methods.set_item("__enter__", enter)?;
    methods.set_item("__exit__", exit)?;
    let counted = py
        .import("types")?
        .getattr("SimpleNamespace")?
        .call((), Some(&methods))?;
    publication.setattr("capture", counted)
}

/// Lose the database session at the next statement that contains `marker`.
fn lose_session_at(py: Python<'_>, marker: &'static str, armed: Arc<AtomicBool>) -> PyResult<()> {
    let class = py
        .import("plangraph.keeper.db_pg")?
        .getattr("PgConnection")?;
    let execute = class.getattr("execute")?.unbind();
    let probe = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let py = args.py();
        if args.get_item(1)?.extract::<String>()?.contains(marker) && armed.swap(false, Relaxed) {
            let lost = py
                .import("plangraph.keeper.errors")?
                .getattr("ConnectionLost")?;
            return Err(PyErr::from_value(lost.call1(("statement",))?));
        }
        execute.bind(py).call(args, kwargs).map(Bound::unbind)
    })?;
    let method = py
        .import("functools")?
        .call_method1("partialmethod", (probe,))?;
    class.setattr("execute", method)
}

case!(
    /// A Keeper whose program arrived before its migration serves and caches as before.
    keeper_snapshot_cache_serves_the_old_schema,
    |f| {
        finished_task(f);
        let first = same_as_fresh(f);
        assert_eq!(task(&first)["effective_state"], "done");
        assert_eq!(task(&first)["deployment"]["disposition"], "unknown");
        assert_eq!(first["effective_counts"]["done"], 1);
    }
);

case!(
    /// Deployment rows change the next snapshot although no event records the change.
    keeper_snapshot_cache_follows_deployment_rows,
    |f| {
        finished_task(f);
        let old = same_as_fresh(f);
        assert_eq!(task(&old)["deployment"]["reason"], Value::Null);

        f.sql(INSTALL);
        let migrated = same_as_fresh(f);
        assert_eq!(task(&migrated)["deployment"]["reason"], "historical");

        f.sql("UPDATE keeper_deployment SET disposition='deployed' WHERE key='demo:TASK'");
        let deployed = same_as_fresh(f);
        assert_eq!(task(&deployed)["effective_state"], "deployed");
        assert_eq!(deployed["effective_counts"]["deployed"], 1);

        f.sql("INSERT INTO keeper_deployed_edges VALUES ('demo:GOAL','demo:TASK')");
        let required = same_as_fresh(f);
        assert_eq!(
            row(&required, "demo:GOAL")["depends_on_deployed"],
            json!(["demo:TASK"])
        );

        f.sql("DELETE FROM keeper_deployed_edges");
        let released = same_as_fresh(f);
        assert_eq!(
            row(&released, "demo:GOAL")["depends_on_deployed"],
            json!([])
        );

        f.sql("DELETE FROM keeper_deployment");
        let removed = same_as_fresh(f);
        assert_eq!(removed["effective_counts"]["deployed"], 0);
        for later in [&migrated, &deployed, &required, &released, &removed] {
            assert_eq!(later["head_seq"], old["head_seq"], "no event was written");
        }
    }
);

/// Start with one done task under an open goal, without any deployment table.
fn finished_task(f: &mut Fixture) {
    f.start(30.0);
    f.seed(false);
    f.sql("UPDATE items SET state='done' WHERE key='demo:TASK'");
}

/// Compare every view byte for byte with the uncached reader and require a cache hit.
fn same_as_fresh(f: &Fixture) -> Value {
    let full = f.get("snapshot", "reader");
    assert_eq!(full.status, 200);
    let captures = f.probes.captures.count();
    assert_eq!(f.get("snapshot", "reader").body, full.body);
    assert_eq!(
        f.probes.captures.count(),
        captures,
        "unchanged rows must hit"
    );
    let new = "effective_state,deployment,depends_on_deployed";
    let mixed = "title,project,merged_on_default,effective_state";
    let since = "2099-01-01T00:00:00Z";
    for (query, filters) in [
        ("snapshot".to_owned(), json!({})),
        ("snapshot?open=1".into(), json!({"open":1})),
        ("snapshot?closed=1".into(), json!({"closed":1})),
        (format!("snapshot?fields={new}"), json!({ "fields": new })),
        (
            format!("snapshot?closed=1&fields={mixed}"),
            json!({"closed":1,"fields":mixed}),
        ),
        (
            "snapshot?open=1&blocks=aliases,progress".into(),
            json!({"open":1,"blocks":"aliases,progress"}),
        ),
        (format!("snapshot?since={since}"), json!({ "since": since })),
    ] {
        let cached = f.get(&query, "reader");
        assert_eq!(cached.status, 200, "{query}");
        assert_eq!(
            String::from_utf8(cached.body).unwrap(),
            String::from_utf8(f.uncached("snapshot", filters)).unwrap(),
            "{query}"
        );
    }
    full.json()
}

/// Select one snapshot item.
fn row<'a>(snapshot: &'a Value, key: &str) -> &'a Value {
    snapshot["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["key"] == key)
        .unwrap()
}

/// Select the task whose deployment the cases change.
fn task(snapshot: &Value) -> &Value {
    row(snapshot, "demo:TASK")
}
