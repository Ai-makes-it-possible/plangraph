//! Verify capture concurrency and file lifecycle through the daemon.
use super::{
    fixture::{http, publish, run, Fixture},
    hooks::{http_agent, until},
    priority,
};
use pyo3::{prelude::*, IntoPyObjectExt};
use serde_json::{json, Value};
use std::{fs, sync::atomic::Ordering::Relaxed, thread};

case!(
    /// Verify one graph capture and signature under real concurrent readers and flush.
    keeper_snapshot_cache_coalesces_one_head,
    |f| {
        f.start(30.0);
        f.seed(false);
        let captures = f.probes.captures.count();
        let signs = f.probes.signs.count();
        let gate = f.probes.captures.pause();
        let url = f.endpoint.clone();
        let token = f.token("reader");
        let url2 = url.clone();
        let token2 = token.clone();
        let first = thread::spawn(move || http(&url, "snapshot", &token));
        gate.reached();
        let closed = f.probes.read_closes.load(Relaxed);
        let second = thread::spawn(move || http(&url2, "snapshot", &token2));
        let server = f.server_ref();
        f.server(|server| {
            server
                .getattr("snapshot_writer")?
                .call_method0("mark")
                .map(drop)
        });
        let flush = thread::spawn(move || {
            Python::attach(|py| {
                server
                    .bind(py)
                    .call_method0("flush_snapshot")
                    .unwrap()
                    .unbind()
            })
        });
        until(|| (f.probes.read_closes.load(Relaxed) >= closed + 2).then_some(()));
        assert_eq!(f.get("whoami", "router").status, 200);
        drop(gate);
        let first = first.join().unwrap();
        let second = second.join().unwrap();
        flush.join().unwrap();
        assert_eq!((first.status, second.status), (200, 200));
        assert_eq!(first.body, second.body);
        assert_eq!(f.get("snapshot", "reader").body, first.body);
        assert_eq!(f.probes.captures.count() - captures, 1);
        assert_eq!(f.probes.signs.count() - signs, 1);
        let records = f.journal.records("snapshot_serve_timing", 3);
        assert_eq!(
            records
                .iter()
                .filter(|row| row.contains("cache=build"))
                .count(),
            1
        );
        assert!(records
            .iter()
            .filter(|row| !row.contains("cache=build"))
            .all(|row| row.contains("build_ms=0 encode_ms=0")));
        f.verify().unwrap();
    }
);

case!(
    /// Exercise rollback, superseded committed reads and the older publication fence.
    keeper_snapshot_cache_advances_on_committed_head,
    |f| {
        f.start(30.0);
        let empty = f.get("snapshot", "reader").json();
        assert_eq!(empty["head_seq"], 0);
        assert!(empty["head"].is_null());
        f.seed(false);
        let gate = f.probes.captures.pause();
        let url = f.endpoint.clone();
        let token = f.token("reader");
        let old = thread::spawn(move || http(&url, "snapshot", &token));
        gate.reached();
        f.sql("BEGIN; INSERT INTO aliases(old_key,new_key) VALUES ('demo:ROLLBACK','demo:TASK'); ROLLBACK;");
        f.sql("INSERT INTO aliases(old_key,new_key) VALUES ('demo:OLD','demo:TASK'); INSERT INTO evidence(key,epoch,kind,ref,verified) VALUES ('demo:TASK',0,'decision','{\"id\":\"D-1\"}',1)");
        priority(f, 8);
        let closed = f.probes.read_closes.load(Relaxed);
        let auth = f.probes.auth.count();
        let url = f.endpoint.clone();
        let token = f.token("reader");
        let next = thread::spawn(move || http(&url, "snapshot", &token));
        until(|| (f.probes.read_closes.load(Relaxed) > closed).then_some(()));
        drop(gate);
        let prior = old.join().unwrap().json();
        let current = next.join().unwrap().json();
        assert!(prior["aliases"].get("demo:OLD").is_none());
        assert_eq!(current["aliases"]["demo:OLD"], "demo:TASK");
        assert!(current["aliases"].get("demo:ROLLBACK").is_none());
        assert!(current["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["evidence"][0]["ref"]["id"] == "D-1"));
        let expected =
            f.db.query_one("SELECT seq,hash FROM events ORDER BY seq DESC LIMIT 1", &[])
                .unwrap();
        assert_eq!(current["head_seq"], expected.get::<_, i64>(0));
        assert_eq!(current["head"], expected.get::<_, String>(1));
        assert!(
            f.probes.auth.count() >= auth + 2,
            "superseded reader did not reauthorize"
        );

        let gate = f.probes.publishes.pause();
        let server = f.server_ref();
        let old_writer = thread::spawn(move || publish(&server).unwrap());
        gate.reached();
        priority(f, 9);
        f.publish().unwrap();
        let head = f.pair();
        drop(gate);
        old_writer.join().unwrap();
        assert_eq!(f.pair(), head);
        f.verify().unwrap();

        let current = f.get("snapshot", "reader").json();
        let seq = current["head_seq"].as_u64().unwrap();
        let hash = if current["head"] == "different" {
            "fork"
        } else {
            "different"
        };
        f.probes
            .heads
            .replace(Python::attach(|py| (seq, hash).into_py_any(py).unwrap()));
        assert_eq!(f.get("snapshot", "reader").status, 503);
        assert_eq!(f.stop(), Some(75));
    }
);

case!(
    /// Keep failed capture and signing retryable and recover a torn pair without resigning.
    keeper_snapshot_cache_retries_failed_generations,
    |f| {
        f.start(30.0);
        let old = f.pair();
        f.seed(false);
        f.probes
            .captures
            .fail("plangraph.keeper.errors", "ConnectionLost");
        assert_eq!(f.get("snapshot", "reader").status, 503);
        let gate = f.probes.captures.pause();
        let url = f.endpoint.clone();
        let credential = f.token("reader");
        let first_url = url.clone();
        let first_credential = credential.clone();
        let first = thread::spawn(move || http(&first_url, "snapshot", &first_credential));
        gate.reached();
        let closed = f.probes.read_closes.load(Relaxed);
        f.probes
            .signs
            .fail("plangraph.keeper.snapshot_sign", "SignError");
        let follower = thread::spawn(move || http(&url, "snapshot", &credential));
        until(|| (f.probes.read_closes.load(Relaxed) > closed).then_some(()));
        drop(gate);
        assert_eq!(first.join().unwrap().status, 500);
        assert_eq!(follower.join().unwrap().status, 503);
        assert_eq!(f.pair(), old);
        assert_eq!(f.get("snapshot", "reader").status, 200);
        let sign_count = f.probes.signs.count();
        let body = f.root.path().join("plan.snapshot.json");
        fs::remove_file(&body).unwrap();
        fs::create_dir(&body).unwrap();
        let error = f.publish().unwrap_err();
        assert!(Python::attach(
            |py| error.is_instance_of::<pyo3::exceptions::PyOSError>(py)
        ));
        fs::remove_dir(&body).unwrap();
        fs::write(&body, old.0).unwrap();
        assert!(f.verify().is_err());
        fs::remove_file(f.root.path().join("snapshot.key")).unwrap();
        f.publish().unwrap();
        f.verify().unwrap();
        assert_eq!(f.probes.signs.count(), sign_count);
    }
);

case!(
    /// Exercise startup, zero debounce, background publication, flush and restart.
    keeper_snapshot_cache_keeps_file_lifecycle,
    |f| {
        f.start(0.0);
        assert_eq!((f.probes.captures.count(), f.probes.signs.count()), (1, 1));
        let owner =
            f.server(|server| Ok(server.getattr("_native_snapshot_cache")?.as_ptr() as usize));
        assert_eq!(f.get("snapshot", "reader").status, 200);
        assert_eq!((f.probes.captures.count(), f.probes.signs.count()), (1, 1));
        let files = f.journal.records("snapshot_file_timing", 1).len();
        let rejected = f.server(|server| {
            let lock = server.getattr("lock")?;
            lock.call_method0("acquire")?;
            let result = publish(&server.clone().unbind());
            lock.call_method0("release")?;
            Ok(result.is_err())
        });
        assert!(rejected);
        // The reaper's own startup write can record itself first.
        assert!(
            f.journal.records("snapshot_file_timing", files + 1)[files..]
                .iter()
                .any(|row| row.contains("outcome=error"))
        );
        assert_eq!(
            f.server(|server| Ok(server.getattr("_native_snapshot_cache")?.as_ptr() as usize)),
            owner
        );
        f.seed(false);
        f.server(|server| server.call_method0("stop_reaper").map(drop));
        f.probes.writes.fail("builtins", "OSError");
        let old_pair = f.pair();
        let client = http_agent();
        let committed = client
            .post(format!("{}/v1/set_priority", f.endpoint))
            .header("Authorization", format!("Bearer {}", f.token("router")))
            .send_json(json!({"key":"demo:TASK","n":8}))
            .unwrap();
        assert_eq!(committed.status().as_u16(), 200);
        assert_eq!(
            f.pair(),
            old_pair,
            "failed synchronous write should leave the old pair"
        );
        let current = f.get("snapshot", "reader");
        let signs = f.probes.signs.count();
        f.server(|server| server.call_method0("start_reaper").map(drop));
        until(|| {
            (serde_json::from_slice::<Value>(&f.pair().0).unwrap()["head"]
                == current.json()["head"])
                .then_some(())
        });
        assert_eq!(
            f.probes.signs.count(),
            signs,
            "reaper should publish the signed artifact"
        );
        assert_eq!(current.body, f.uncached("snapshot", json!({})));
        compare_uncached_pair(f);
        fs::remove_file(f.root.path().join("plan.snapshot.json.sig")).unwrap();
        let signed = f.probes.signs.count();
        f.publish().unwrap();
        f.verify().unwrap();
        assert_eq!(f.probes.signs.count(), signed);
        priority(f, 9);
        assert_eq!(f.stop(), Some(0));
        f.start(0.01);
        assert_eq!(
            serde_json::from_slice::<Value>(&f.pair().0).unwrap()["head"],
            f.get("snapshot", "reader").json()["head"]
        );
        priority(f, 10);
        f.server(|server| {
            server
                .getattr("snapshot_writer")?
                .call_method0("mark")
                .map(drop)
        });
        let expected = f.get("snapshot", "reader").json()["head"].clone();
        until(|| {
            (serde_json::from_slice::<Value>(&f.pair().0).unwrap()["head"] == expected)
                .then_some(())
        });
        priority(f, 7);
        f.server(|server| {
            server.getattr("snapshot_writer")?.call_method0("mark")?;
            server.call_method0("flush_snapshot").map(drop)
        });
        f.verify().unwrap();
        let ready = f.get("ready?fmt=json&all=1", "reader").json();
        let uncached: Value =
            serde_json::from_slice(&f.uncached("ready_data", json!({"n":null}))).unwrap();
        assert_eq!(ready, uncached);
        assert_eq!(f.stop(), Some(0));
        f.configure("snapshot_debounce_s", json!(0));
        lazy_install(f);
    }
);

/// Race the first two readers on a fresh server that has not published a file.
fn lazy_install(f: &Fixture) {
    let (server, url, runner) = Python::attach(|py| {
        let api = py.import("plangraph.keeper.api").unwrap();
        let config = f.config(py).unwrap();
        let store = f.world.bind(py).getattr("store").unwrap();
        let server = api
            .getattr("KeeperHTTPServer")
            .unwrap()
            .call1((("127.0.0.1", 0), store, config))
            .unwrap();
        assert!(!server.hasattr("_native_snapshot_cache").unwrap());
        let (_, port): (String, u16) = server.getattr("server_address").unwrap().extract().unwrap();
        let run = server.clone().unbind();
        let runner = thread::spawn(move || {
            Python::attach(|py| run.bind(py).call_method0("serve_forever").unwrap().unbind())
        });
        (server.unbind(), format!("http://127.0.0.1:{port}"), runner)
    });
    let slot = || {
        Python::attach(|py| {
            server
                .bind(py)
                .getattr("_native_snapshot_cache")
                .unwrap()
                .as_ptr() as usize
        })
    };
    let gate = f.probes.captures.pause();
    let closed = f.probes.read_closes.load(Relaxed);
    let captures = f.probes.captures.count();
    let user = f.token("reader");
    let first_url = url.clone();
    let first_user = user.clone();
    let first_auth = f.probes.auth.pause();
    let first = thread::spawn(move || http(&first_url, "snapshot", &first_user));
    first_auth.reached();
    let second_auth = f.probes.auth.pause();
    let next = thread::spawn(move || http(&url, "snapshot", &user));
    second_auth.reached();
    Python::attach(|py| assert!(!server.bind(py).hasattr("_native_snapshot_cache").unwrap()));
    drop(first_auth);
    drop(second_auth);
    gate.reached();
    let started = slot();
    until(|| (f.probes.read_closes.load(Relaxed) > closed).then_some(()));
    drop(gate);
    let first = first.join().unwrap();
    let next = next.join().unwrap();
    Python::attach(|py| {
        server.bind(py).call_method0("shutdown").unwrap();
        server.bind(py).call_method0("server_close").unwrap();
    });
    runner.join().unwrap();
    assert_eq!((first.status, next.status), (200, 200));
    assert_eq!(first.body, next.body);
    assert_eq!(slot(), started);
    assert_eq!(f.probes.captures.count() - captures, 1);
}

/// Compare with the unchanged publisher using the same committed store and signing key.
fn compare_uncached_pair(f: &Fixture) {
    let path = f.root.path().join("uncached.json");
    f.server(|server| {
        let config = server.getattr("config")?;
        let previous = config.getattr("snapshot")?;
        config.setattr("snapshot", &path)?;
        let result = server
            .py()
            .import("plangraph.keeper.snapshot_io")?
            .call_method1("write_snapshot", (server, server.getattr("system")?));
        config.setattr("snapshot", previous)?;
        result.map(drop)
    });
    assert_eq!(
        f.pair(),
        (
            fs::read(path).unwrap(),
            fs::read(f.root.path().join("uncached.json.sig")).unwrap()
        )
    );
}
