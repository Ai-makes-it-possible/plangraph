//! Exercise the native batch graph on isolated Keeper PostgreSQL schemas.
use pyo3::{
    exceptions::PyRuntimeError,
    prelude::*,
    types::{PyCFunction, PyDict},
};
use serde_json::Value;
use std::process::Command;

mod behavior;
mod benchmark;
mod database;
mod fixture;
mod http;
mod live_size;
mod parity;
mod profile;
mod reader;
mod reload;
mod request_timing;
use profile::profile_uses_requested_path;

const CHILD: &str = "PG_BATCH_GRAPH_TEST_CHILD";

pub(super) const POSTGRES_TESTS: &[crate::harness::Trial] = crate::harness::trials!["keeper_batch_graph::";
    live_size::live_size_mixed_batch_bounds_locked_work,
    parity::final_validation_reuses_prepared_and_final_findings,
    parity::replacing_dependencies_only_writes_changed_pairs,
    parity::answers_equal_the_recorded_ones,
    http::slice_creates_keep_the_prefetched_graph,
    http::cold_oversight_uses_the_prefetch_before_and_after_begin,
    http::oversight_rechecks_a_prefetched_refusal_after_release,
    http::unsupported_idempotency_key_does_no_graph_io,
    http::first_daemon_batch_has_hooks_before_ready,
    http::reads_committed_items_outside_the_http_lock,
    behavior::a_change_sees_the_change_before_it,
    behavior::a_caller_that_alters_its_items_changes_nothing_else,
    behavior::a_refused_change_leaves_no_trace_in_the_held_graph,
    behavior::an_unreadable_position_reads_inside_the_lock,
    behavior::the_graph_ends_with_every_way_out,
    four_hundred_changes_read_the_item_table_at_most_twice,
    the_number_of_statements_does_not_grow_with_the_graph,
    a_commit_between_reading_and_lock_is_seen,
    the_lock_hold_stays_within_the_regression_budget,
];

pub(super) const LOCAL_TESTS: &[crate::harness::Trial] = crate::harness::trials!["keeper_batch_graph::";
    inherited_database_is_ignored_without_test_permission,
    database::creates_the_schema_in_the_migration_transaction,
    fixture::counts_savepoint_and_release_for_each_change,
    fixture::statements::counts_equivalent_full_reads_and_ignores_filtered_queries,
    profile_uses_requested_path,
    benchmark::rejects_an_undersized_fixture_before_seeding,
    reader::opens_the_reader_without_the_http_lock,
    reader::enters_the_transaction_without_the_http_lock,
    reload::counts_direct_writer_point_reads,
    request_timing::counts_snapshot_and_response_in_the_dispatch_hold,
];

/// An inherited Keeper target must never enable a database trial, even in child mode.
pub(crate) fn inherited_database_is_ignored_without_test_permission() {
    let selector = "keeper_batch_graph::a_commit_between_reading_and_lock_is_seen";
    for child in [false, true] {
        let mut command = Command::new(std::env::current_exe().unwrap());
        pg_worker_core::test_postgres::sanitize(&mut command);
        command
            .args(["--exact", selector, "--include-ignored"])
            .env("PG_DSN", "invalid fixture DSN")
            .env("PG_SCHEMA", "inherited_schema")
            .env_remove(CHILD);
        if child {
            command.env(CHILD, "1");
        }
        let output = command.output().unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(
            output.status.success()
                && stdout.contains(&format!("test {selector} ... ignored"))
                && stdout.contains("test result: ok. 0 passed; 0 failed; 1 ignored"),
            "child marker {child} enabled the fixture without test permission:\n{stdout}"
        );
    }
}

/// Check fixture availability at runtime, including inside the sanitized child.
pub(super) fn postgres_available() -> bool {
    pg_worker_core::test_postgres::authorized_dsn().is_some()
}

/// Isolate Python class hooks and require the same explicit DSN as the CI fixture.
fn postgres(module: &str, name: &str, test: impl FnOnce(Python<'_>)) {
    if std::env::var_os(CHILD).is_none() {
        print!("{}", postgres_child(module, name, |_| {}));
        return;
    }
    batch_dsn();
    with_python(|py| database::with_connect_timeout(py, || test(py)).unwrap());
}

/// Accept only the opted-in test DSN and a child without inherited connection settings.
fn batch_dsn() -> String {
    let dsn = pg_worker_core::test_postgres::authorized_dsn()
        .expect("batch graph fixture requires PLANGRAPH_TEST_PG_DSN");
    if std::env::var_os(CHILD).is_some() {
        assert!(
            !std::env::vars_os().any(|(key, _)| {
                let key = key.to_string_lossy();
                matches!(key.as_ref(), "PG_DSN" | "PG_SCHEMA" | "PG_KEEPER_BACKEND")
                    || (key.starts_with("PG") && !key.starts_with("PG_"))
            }),
            "batch graph fixture child refuses inherited PostgreSQL settings"
        );
    }
    dsn
}

/// Load the embedded Keeper package and its dependencies for socket-free or database trials.
fn with_python(test: impl FnOnce(Python<'_>)) {
    Python::attach(|py| {
        let root = crate::test_python::cargo_manifest::manifest_dir().join("../..");
        let sys_path = py.import("sys").unwrap().getattr("path").unwrap();
        for directory in ["src", "tests"] {
            let path = root.join(directory);
            sys_path
                .call_method1("insert", (0, path.to_str().expect("Python import path")))
                .unwrap();
        }
        super::keeper_snapshot_cache::install_packages(py).unwrap();
        test(py);
    });
}

/// Run one trial with its own Python class hooks and an optional fixture setting.
fn postgres_child(module: &str, name: &str, configure: impl FnOnce(&mut Command)) -> String {
    let dsn = batch_dsn();
    let (_, module) = module.split_once("::").unwrap();
    let selector = format!("{module}::{name}");
    let python = crate::test_python::command();
    let mut child = Command::new(std::env::current_exe().unwrap());
    pg_worker_core::test_postgres::sanitize(&mut child);
    crate::test_python::copy_command_env(&python, &mut child);
    child
        .args(["--exact", &selector, "--include-ignored", "--nocapture"])
        .env(CHILD, "1")
        .env("PLANGRAPH_TEST_PG_DSN", dsn)
        .env_remove("PG_SCHEMA");
    configure(&mut child);
    let output = child.output().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    assert!(
        output.status.success()
            && stdout
                .lines()
                .any(|line| line.starts_with("test result: ok. 1 passed;")),
        "{selector} did not complete in the PostgreSQL fixture:\n{stdout}"
    );
    stdout
}

/// Install the bindings by starting the production daemon with a socket-free serve callback.
fn install(py: Python<'_>) -> PyResult<()> {
    start_daemon(py, |_| Ok(()))
}

/// Keep the observer below the production bindings and run the probe before ready.
fn start_daemon(py: Python<'_>, probe: fn(Python<'_>) -> PyResult<()>) -> PyResult<()> {
    fixture::Counted::install(py)?;
    let run = PyCFunction::new_closure(py, None, None, move |args, _| {
        probe(args.py())?;
        Ok::<_, PyErr>(0)
    })?;
    let daemon = py.import("plangraph.keeper.daemon")?;
    let patch = py
        .import("unittest.mock")?
        .getattr("patch")?
        .call_method1("object", (&daemon, "run", run))?;
    let config = py.import("types")?.call_method0("SimpleNamespace")?;
    config.setattr("_data", PyDict::new(py))?;
    in_context(&patch, || {
        let status =
            plangraph_cli::keeper_policy::run_keeper_daemon(&config, PyDict::new(py).as_any())
                .map_err(PyRuntimeError::new_err)?;
        assert_eq!(status, 0);
        Ok(())
    })
}

/// Leave a Python context manager with its original exception on error.
fn in_context<T>(manager: &Bound<'_, PyAny>, work: impl FnOnce() -> PyResult<T>) -> PyResult<T> {
    manager.call_method0("__enter__")?;
    let result = work();
    let py = manager.py();
    match &result {
        Ok(_) => manager.call_method1("__exit__", (py.None(), py.None(), py.None()))?,
        Err(err) => manager.call_method1(
            "__exit__",
            (err.get_type(py), err.value(py), err.traceback(py)),
        )?,
    };
    result
}

/// Bound the full graph reads in the 400-op mixed batch.
pub(crate) fn four_hundred_changes_read_the_item_table_at_most_twice() {
    postgres(
        module_path!(),
        "four_hundred_changes_read_the_item_table_at_most_twice",
        |py| {
            install(py).unwrap();
            let record = benchmark::run(py, 3400, 100).unwrap();
            println!("{record}");
            assert_eq!(record["ops"], 400);
            assert!(record["items"].as_u64().unwrap() <= 2, "{record}");
            assert!(record["edges"].as_u64().unwrap() <= 2, "{record}");
        },
    );
}

/// Keep SQL statement counts independent of the number of untouched graph rows.
pub(crate) fn the_number_of_statements_does_not_grow_with_the_graph() {
    postgres(
        module_path!(),
        "the_number_of_statements_does_not_grow_with_the_graph",
        |py| {
            install(py).unwrap();
            let small = benchmark::run(py, 12, 2).unwrap();
            let large = benchmark::run(py, 3400, 2).unwrap();
            // An unrelated transaction can move the cluster-wide snapshot.
            let statements = |sample: &Value| {
                sample["sql"].as_u64().unwrap() - sample["reconciliations"].as_u64().unwrap()
            };
            assert_eq!(statements(&small), statements(&large), "{small} {large}");
        },
    );
}

/// A commit before the write transaction refreshes only changed rows.
pub(crate) fn a_commit_between_reading_and_lock_is_seen() {
    postgres(
        module_path!(),
        "a_commit_between_reading_and_lock_is_seen",
        |py| {
            install(py).unwrap();
            reload::exercise(py).unwrap();
        },
    );
}

/// Allow room for fixture variance while guarding the measured lock hold.
pub(crate) fn the_lock_hold_stays_within_the_regression_budget() {
    const REGRESSION_LIMIT_MS: f64 = 6_000.0;
    postgres(
        module_path!(),
        "the_lock_hold_stays_within_the_regression_budget",
        |py| {
            install(py).unwrap();
            let records = (0..3)
                .map(|_| benchmark::sample(py).unwrap())
                .collect::<Vec<_>>();
            benchmark::profile(py).unwrap();
            let result = Value::Array(records);
            println!("{result}");
            assert!(
                result
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|run| run["hold_ms"].as_f64().unwrap() < REGRESSION_LIMIT_MS),
                "stress fixture exceeded the {REGRESSION_LIMIT_MS} ms regression limit: {result}"
            );
        },
    );
}
