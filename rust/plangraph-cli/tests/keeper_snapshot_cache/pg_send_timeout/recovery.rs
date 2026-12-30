//! Exercise the daemon's fatal and clean exits over real storage with no HTTP listener.
use super::{backend_pid, socket_timeout};
use postgres::{Client, NoTls};
use pyo3::{
    exceptions::PyRuntimeError,
    prelude::*,
    types::{PyCFunction, PyDict},
};
use std::{
    sync::{
        atomic::{AtomicI32, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use url::Url;

const INTERRUPTED: &str = "timeout fixture interrupted write";
const RESTARTED: &str = "timeout fixture restarted write";

/// Connect a control session using only the validated service address.
pub(super) fn admin(endpoint: &Url) -> Client {
    let mut config: postgres::Config = endpoint
        .as_str()
        .parse()
        .expect("invalid fixture control connection");
    config
        .connect_timeout(Duration::from_secs(4))
        .options("-c statement_timeout=10000")
        .connect(NoTls)
        .unwrap_or_else(|_| panic!("connect the CI fixture control session"))
}

/// Keep the daemon socketless and forbid touching a conflicting advisory lock holder.
pub(super) fn install_socketless_startup(
    py: Python<'_>,
    daemon: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let refuse_foreign_lock = PyCFunction::new_closure(py, None, None, |_, _| {
        Err::<(), _>(PyRuntimeError::new_err(
            "fixture advisory lock is already held",
        ))
    })?;
    py.import("plangraph.keeper.db_pg")?
        .setattr("_terminate_preboot_holder", refuse_foreign_lock)?;
    let factory = PyCFunction::new_closure(py, None, None, |args, _| {
        let config = args.get_item(1)?;
        let options = config.getattr("db_options")?;
        let schema = options.get_item("schema")?.extract::<String>()?;
        let dsn = options.get_item("dsn")?.extract::<String>()?;
        socketless_server(&args.get_item(0)?, &config.getattr("db")?, &schema, &dsn)
            .map(Bound::unbind)
    })?;
    let noop = PyCFunction::new_closure(py, None, None, |args, _| args.py().None())?;
    let api = py.import("plangraph.keeper.api")?;
    api.setattr("make_server", factory)?;
    api.setattr("write_snapshot", &noop)?;
    for name in [
        "_install_signals",
        "_host_samples_loop",
        "write_loaded_state",
    ] {
        daemon.setattr(name, &noop)?;
    }
    py.import("plangraph.keeper.outage")?
        .setattr("check_and_record", noop)
}

/// Allocate the real API class without its socket-binding constructor.
pub(super) fn socketless_server<'py>(
    store: &Bound<'py, PyAny>,
    path: &Bound<'py, PyAny>,
    schema: &str,
    dsn: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let py = store.py();
    let class = py
        .import("plangraph.keeper.api")?
        .getattr("KeeperHTTPServer")?;
    let server = class.call_method1("__new__", (&class,))?;
    server.setattr("store", store)?;
    server.setattr(
        "system",
        py.import("plangraph.keeper.auth")?
            .call_method1("Principal", ("system", "system"))?,
    )?;
    server.setattr(
        "lock",
        py.import("plangraph.keeper.timing")?
            .call_method0("KeeperLock")?,
    )?;
    server.setattr(
        "_read_audits",
        py.import("queue")?.call_method0("SimpleQueue")?,
    )?;
    server.setattr("_fatal_lock", py.import("threading")?.call_method0("Lock")?)?;
    server.setattr("fatal_reason", py.None())?;
    server.setattr("anchorer", py.None())?;
    server.setattr("read_path", path)?;
    server.setattr("read_schema", schema)?;
    server.setattr("read_dsn", dsn)?;
    let noop = PyCFunction::new_closure(py, None, None, |args, _| args.py().None())?;
    for name in [
        "serve_forever",
        "shutdown",
        "server_close",
        "start_reaper",
        "stop_reaper",
    ] {
        server.setattr(name, &noop)?;
    }
    Ok(server)
}

/// Verify an interrupted write rolls back, then restart and commit through a fresh writer.
pub(super) fn verify(
    run: &Bound<'_, PyAny>,
    cfg: &Bound<'_, PyAny>,
    endpoint: &Url,
    schema: &str,
) -> PyResult<()> {
    let py = run.py();
    let old_writer = Arc::new(AtomicI32::new(0));
    let killed = Arc::clone(&old_writer);
    let target = endpoint.clone();
    let owner = schema.to_owned();
    let lose = PyCFunction::new_closure(py, None, None, move |args, _| {
        let pid = interrupt_write(&args.get_item(0)?, &target, &owner)?;
        killed.store(pid, Ordering::Relaxed);
        Ok::<_, PyErr>(())
    })?;
    let ready = PyDict::new(py);
    ready.set_item("ready", lose)?;
    assert_eq!(run.call((cfg,), Some(&ready))?.extract::<i32>()?, 75);
    let mut check = admin(endpoint);
    assert_eq!(audit_count(&mut check, schema, INTERRUPTED), 0);
    let lock_key = py
        .import("plangraph.keeper.db_pg")?
        .getattr("_SINGLETON_LOCK")?
        .extract()?;
    wait_for_lock_release(&mut check, schema, lock_key);

    let restarted = PyCFunction::new_closure(py, None, None, move |args, _| {
        let server = args.get_item(0)?;
        let store = server.getattr("store")?;
        let raw = store.getattr("conn")?.getattr("_raw")?;
        let previous = old_writer.load(Ordering::Relaxed);
        assert!(previous > 0, "lost writer was observed before restart");
        assert_ne!(backend_pid(&raw)?, previous);
        assert_eq!(socket_timeout(&raw)?, 60000);
        store.call_method1("audit_auth_failure", (RESTARTED,))?;
        server.call_method0("on_fatal")?; // Set the normal stop event, without recording a fatal reason.
        Ok::<_, PyErr>(())
    })?;
    ready.set_item("ready", restarted)?;
    assert_eq!(run.call((cfg,), Some(&ready))?.extract::<i32>()?, 0);
    assert_eq!(audit_count(&mut check, schema, RESTARTED), 1);
    Ok(())
}

/// Observe the old daemon's server-side lock release before testing acquisition again.
fn wait_for_lock_release(admin: &mut Client, schema: &str, lock_key: i32) {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        pg_worker_core::test_process::checkpoint(deadline)
            .expect("old fixture daemon kept its advisory lock");
        let locked: bool = admin.query_one(
            "SELECT EXISTS (SELECT 1 FROM pg_locks
             WHERE locktype = 'advisory' AND granted AND objsubid = 2
               AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
               AND classid::bigint = $1::integer AND objid::bigint = (hashtext($2)::bigint & 4294967295))",
            &[&lock_key, &schema],
        ).unwrap_or_else(|_| panic!("observe release of the owned fixture lock")).get(0);
        if !locked {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Cause the owned writer to block on its own audit table, then terminate only that backend.
fn interrupt_write(server: &Bound<'_, PyAny>, endpoint: &Url, schema: &str) -> PyResult<i32> {
    let py = server.py();
    let writer = server.getattr("store")?.getattr("conn")?;
    let raw = writer.getattr("_raw")?;
    assert_eq!(socket_timeout(&raw)?, 60000);
    let pid = backend_pid(&raw)?;
    let mut locker = admin(endpoint);
    let mut lock = locker
        .transaction()
        .unwrap_or_else(|_| panic!("start fixture blocker"));
    assert!(
        lock.batch_execute(&format!(
            "LOCK TABLE {schema}.audit_log IN ACCESS EXCLUSIVE MODE"
        ))
        .is_ok(),
        "lock owned audit table"
    );
    let mut killer = admin(endpoint);
    let started: String = killer.query_one(
        "SELECT backend_start::text FROM pg_stat_activity
         WHERE pid = $1 AND application_name = $2 AND datname = current_database() AND pid <> pg_backend_pid()",
        &[&pid, &schema],
    ).unwrap_or_else(|_| panic!("identify this fixture's writer backend")).get(0);
    let owner = schema.to_owned();
    let worker = thread::spawn(move || terminate_blocked_write(killer, pid, &owner, &started));
    let audit = ("audit_auth_failure", (INTERRUPTED,), PyDict::new(py));
    let write = server.call_method1("_apply_read_audits", ([audit],));
    py.detach(move || worker.join().expect("terminate the owned blocked writer"));
    write?;
    assert!(writer.getattr("lost")?.extract::<bool>()?);
    assert_eq!(
        server.getattr("fatal_reason")?.extract::<String>()?,
        "postgres connection lost"
    );
    Ok(pid)
}

/// Wait for a matching writer identity and a pending lock on the fixture-specific table.
fn terminate_blocked_write(mut admin: Client, pid: i32, schema: &str, started: &str) {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        pg_worker_core::test_process::checkpoint(deadline)
            .expect("fixture writer did not wait on its audit table");
        let result = admin.query_opt(
            "SELECT pg_terminate_backend(a.pid, 2000) FROM pg_stat_activity a
             WHERE a.pid = $1 AND a.application_name = $2 AND a.backend_start::text = $3
               AND a.datname = current_database() AND a.wait_event_type = 'Lock'
               AND a.query LIKE 'INSERT INTO audit_log(%'
               AND EXISTS (SELECT 1 FROM pg_locks l JOIN pg_class c ON c.oid = l.relation
                           JOIN pg_namespace n ON n.oid = c.relnamespace
                           WHERE l.pid = a.pid AND NOT l.granted AND l.locktype = 'relation'
                             AND l.database = (SELECT oid FROM pg_database WHERE datname = current_database())
                             AND c.relname = 'audit_log' AND n.nspname = $2)",
            &[&pid, &schema, &started],
        ).unwrap_or_else(|_| panic!("observe the isolated fixture's blocked audit write"));
        if let Some(result) = result {
            assert!(result.get::<_, bool>(0), "fixture writer terminated");
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Read durable evidence only from the fixture's owned table.
fn audit_count(admin: &mut Client, schema: &str, marker: &str) -> i64 {
    admin
        .query_one(
            &format!("SELECT count(*) FROM {schema}.audit_log WHERE msg = $1"),
            &[&marker],
        )
        .unwrap_or_else(|_| panic!("read the owned audit table"))
        .get(0)
}
