//! Exercise the native batch graph on isolated Keeper PostgreSQL schemas.
use pyo3::prelude::*;
use serde_json::Value;
use std::{path::Path, process::Command};

mod behavior;
mod benchmark;
mod fixture;
mod http;
mod live_size;
mod parity;
mod reader;
mod reload;

/// Isolate Python class hooks and require the same explicit DSN as the CI fixture.
fn postgres(module: &str, name: &str, test: impl FnOnce(Python<'_>)) {
    const CHILD: &str = "PG_BATCH_GRAPH_TEST_CHILD";
    let dsn = pg_worker_core::test_postgres::authorized_dsn()
        .expect("batch graph fixture requires PLANGRAPH_TEST_PG_DSN");
    if std::env::var_os(CHILD).is_none() {
        let (_, module) = module.split_once("::").unwrap();
        let selector = format!("{module}::{name}");
        let python = crate::test_python::command();
        let mut child = Command::new(std::env::current_exe().unwrap());
        pg_worker_core::test_postgres::sanitize(&mut child);
        crate::test_python::copy_command_env(&python, &mut child);
        child
            .args(["--exact", &selector, "--include-ignored", "--nocapture"])
            .env(CHILD, "1")
            .env("PG_DSN", dsn)
            .env("PG_KEEPER_BACKEND", "postgres")
            .env_remove("PG_SCHEMA");
        let output = child.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        print!("{stdout}");
        eprint!("{stderr}");
        assert!(
            output.status.success()
                && stdout
                    .lines()
                    .any(|line| line.starts_with("test result: ok. 1 passed;")),
            "{selector} did not complete in the PostgreSQL fixture"
        );
        return;
    }
    Python::attach(|py| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let sys_path = py.import("sys").unwrap().getattr("path").unwrap();
        for directory in ["src", "tests"] {
            sys_path
                .call_method1("insert", (0, root.join(directory)))
                .unwrap();
        }
        super::keeper_snapshot_cache::install_packages(py).unwrap();
        test(py);
    });
}

/// Place the observer underneath the same bindings installed by the daemon.
fn install(py: Python<'_>, with_store_rules: bool) -> PyResult<()> {
    fixture::Counted::install(py)?;
    plangraph_cli::keeper_policy::bind_embedded_batch_graph(py, with_store_rules)
        .map_err(pyo3::exceptions::PyRuntimeError::new_err)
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
#[test]
#[cfg_attr(not(keeper_batch_postgres), ignore = "requires a PostgreSQL fixture")]
fn four_hundred_changes_read_the_item_table_at_most_twice() {
    postgres(
        module_path!(),
        "four_hundred_changes_read_the_item_table_at_most_twice",
        |py| {
            install(py, false).unwrap();
            let record = benchmark::sample(py).unwrap();
            println!("{record}");
            assert_eq!(record["ops"], 400);
            assert!(record["items"].as_u64().unwrap() <= 2, "{record}");
            assert!(record["edges"].as_u64().unwrap() <= 2, "{record}");
        },
    );
}

/// Keep SQL statement counts independent of the number of untouched graph rows.
#[test]
#[cfg_attr(not(keeper_batch_postgres), ignore = "requires a PostgreSQL fixture")]
fn the_number_of_statements_does_not_grow_with_the_graph() {
    postgres(
        module_path!(),
        "the_number_of_statements_does_not_grow_with_the_graph",
        |py| {
            install(py, false).unwrap();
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
#[test]
#[cfg_attr(not(keeper_batch_postgres), ignore = "requires a PostgreSQL fixture")]
fn a_commit_between_reading_and_lock_is_seen() {
    postgres(
        module_path!(),
        "a_commit_between_reading_and_lock_is_seen",
        |py| {
            install(py, false).unwrap();
            reload::exercise(py).unwrap();
        },
    );
}

/// Allow room for fixture variance while guarding the measured lock hold.
#[test]
#[cfg_attr(not(keeper_batch_postgres), ignore = "requires a PostgreSQL fixture")]
fn the_lock_hold_stays_within_the_regression_budget() {
    const REGRESSION_LIMIT_MS: u64 = 6_000;
    postgres(
        module_path!(),
        "the_lock_hold_stays_within_the_regression_budget",
        |py| {
            install(py, false).unwrap();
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
                    .any(|run| run["hold_ms"].as_u64().unwrap() < REGRESSION_LIMIT_MS),
                "target 1 s, open; regression limit {REGRESSION_LIMIT_MS} ms: {result}"
            );
        },
    );
}

/// Use the requested file path directly now that there is one live profile.
fn write_profile(profile: &Bound<'_, PyAny>, path: std::ffi::OsString) -> PyResult<()> {
    profile.call_method1("dump_stats", (std::path::PathBuf::from(path),))?;
    Ok(())
}

#[test]
/// A profile goes to the requested path and is readable by the profiler tools.
fn profile_uses_requested_path() {
    Python::attach(|py| -> PyResult<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("keeper.profile");
        let profile = py.import("cProfile")?.getattr("Profile")?.call0()?;
        let len = py.import("builtins")?.getattr("len")?;
        profile.call_method1("runcall", (len, [1]))?;
        write_profile(&profile, path.clone().into_os_string())?;
        py.import("pstats")?
            .call_method1("Stats", (path.to_str().unwrap(),))?;
        Ok(())
    })
    .unwrap();
}
