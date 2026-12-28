//! PostgreSQL rollout and invalidation coverage through the committed read path.
use super::{
    fixture::{run, Fixture},
    read_trace::{observe, Samples},
};
use plangraph_cli::keeper_deployment_schema::{DECISION_ROWS, INSTALL, SNAPSHOT_READ_REVISION};
use postgres::{Client, NoTls};
use pyo3::prelude::*;

case!(
    /// The shared connection setup forces JIT off for both a writer and a committed reader.
    keeper_sessions_disable_jit,
    |f| {
        f.start(10.0);
        let modes = f.server(|server| {
            let mode = |store: &Bound<'_, PyAny>| -> PyResult<(String, String)> {
                let row = store
                    .getattr("conn")?
                    .call_method1(
                        "execute",
                        ("SELECT setting, source FROM pg_settings WHERE name='jit'",),
                    )?
                    .call_method0("fetchone")?;
                Ok((row.get_item(0)?.extract()?, row.get_item(1)?.extract()?))
            };
            let writer = mode(&server.getattr("store")?)?;
            let manager = server.call_method0("read_store")?;
            let reader = mode(&manager.call_method0("__enter__")?);
            let none = server.py().None();
            manager.call_method1("__exit__", (&none, &none, &none))?;
            Ok([writer, reader?])
        });
        for (setting, source) in modes {
            assert_eq!((setting.as_str(), source.as_str()), ("off", "session"));
        }
    }
);

case!(
    /// Keep compatibility snapshot builds while ready and show read directly before migration 32.
    keeper_reads_bypass_legacy_revision_scans,
    |f| {
        f.configure("reap_interval", serde_json::json!(120));
        f.start(10.0);
        f.seed(false);
        let trace = observe();
        for (version, migration) in [
            ("before native migrations", ""),
            ("30", INSTALL),
            ("31", DECISION_ROWS),
        ] {
            if !migration.is_empty() {
                f.sql(migration);
            }
            assert_eq!(f.get("snapshot", "reader").status, 200);
            let captures = f.probes.captures.count();
            for route in ["ready?fmt=json", "show/demo:TASK?fmt=json"] {
                *trace.lock().unwrap() = Samples::default();
                assert_eq!(
                    f.get(route, "reader").status,
                    200,
                    "schema {version} {route}"
                );
                let samples = trace.lock().unwrap();
                assert!(
                    !samples
                        .queries
                        .iter()
                        .any(|sql| sql.contains("hashtextextended")),
                    "schema {version} {route}: {:?}",
                    samples.queries
                );
                if route.starts_with("show") {
                    assert!(samples
                        .queries
                        .iter()
                        .any(|sql| sql.contains("WITH adjacent")));
                }
            }
            assert_eq!(f.probes.captures.count(), captures);
        }
    }
);

case!(
    /// A real statement timeout on the cache relation leaves the committed reader usable.
    keeper_read_probe_recovers_from_lock_timeout,
    |f| {
        f.sql(INSTALL);
        f.sql(SNAPSHOT_READ_REVISION);
        f.configure("reap_interval", serde_json::json!(120));
        f.start(10.0);
        f.seed(false);
        assert_eq!(f.get("snapshot", "reader").status, 200);
        let route = "show/demo:TASK?fmt=json";
        let baseline = f.get(route, "reader");
        assert_eq!(baseline.status, 200);
        let trace = observe();
        let dsn = pg_worker_core::test_postgres::authorized_dsn().unwrap();
        let mut locker = Client::connect(&dsn, NoTls).unwrap();
        let mut lock = locker.transaction().unwrap();
        lock.batch_execute(&format!(
            "LOCK TABLE {}.keeper_snapshot_read_revision IN ACCESS EXCLUSIVE MODE",
            f.schema
        ))
        .unwrap();
        let reply = f.get(route, "reader");
        lock.rollback().unwrap();
        assert_eq!(
            reply.status,
            200,
            "{}",
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(reply.json(), baseline.json());
        let samples = trace.lock().unwrap();
        assert!(samples
            .queries
            .iter()
            .any(|sql| sql.contains("revision::text")));
        assert!(samples
            .queries
            .iter()
            .any(|sql| sql.starts_with("ROLLBACK TO SAVEPOINT")));
        assert!(samples
            .queries
            .iter()
            .any(|sql| sql.contains("WITH adjacent")));
    }
);

/// Read the migration's singleton in the fixture administrator's search path.
fn revision(f: &mut Fixture) -> i64 {
    f.db.query_one("SELECT revision FROM keeper_snapshot_read_revision", &[])
        .unwrap()
        .get(0)
}

case!(
    /// Train writes change the revision exactly when the open-train inputs change.
    keeper_train_revision_follows_open_projection,
    |f| {
        f.sql(INSTALL);
        f.sql(SNAPSHOT_READ_REVISION);
        for (sql, changes) in [
            (
                "INSERT INTO landing_trains(repo,pr,base,head,manifest,merged)
              VALUES ('fixture',1,'base','head','{}','merged')",
                false,
            ),
            ("UPDATE landing_trains SET cursor=1 WHERE pr=1", false),
            ("DELETE FROM landing_trains WHERE pr=1", false),
            ("TRUNCATE landing_claim_bases, landing_trains", false),
            (
                "INSERT INTO landing_trains(repo,pr,base,head,manifest)
              VALUES ('fixture',1,'base','head','{}')",
                true,
            ),
            ("UPDATE landing_trains SET cursor=1 WHERE pr=1", false),
            ("UPDATE landing_trains SET head='new' WHERE pr=1", true),
            ("UPDATE landing_trains SET head='new' WHERE pr=1", false),
            ("UPDATE landing_trains SET merged='merged' WHERE pr=1", true),
            ("UPDATE landing_trains SET cursor=2 WHERE pr=1", false),
            ("UPDATE landing_trains SET merged=NULL WHERE pr=1", true),
            ("UPDATE landing_trains SET abandoned=1 WHERE pr=1", true),
            ("UPDATE landing_trains SET manifest='[]' WHERE pr=1", false),
            ("UPDATE landing_trains SET abandoned=0 WHERE pr=1", true),
            ("DELETE FROM landing_trains WHERE pr=1", true),
            (
                "INSERT INTO landing_trains(repo,pr,base,head,manifest)
              VALUES ('fixture',1,'base','head','{}')",
                true,
            ),
            ("TRUNCATE landing_claim_bases, landing_trains", true),
        ] {
            let before = revision(f);
            f.sql(sql);
            assert_eq!(revision(f), before + i64::from(changes), "{sql}");
        }
    }
);
