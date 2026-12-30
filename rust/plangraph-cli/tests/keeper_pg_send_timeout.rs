//! Exercise the PostgreSQL connectors through the native Keeper daemon binding.
#![cfg(target_os = "linux")]

#[path = "keeper_pg_send_timeout/fixture.rs"]
mod fixture;
#[path = "keeper_pg_send_timeout/kernel.rs"]
mod kernel;

use pg_worker_core::test_process;
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};

const CHILD: &str = "PLANGRAPH_KEEPER_SEND_TIMEOUT_TEST_CHILD";
const MARKER: &str = "send-timeout-fixture-marker";

/// Give each test its own interpreter and strip inherited database settings.
fn isolated(name: &str) -> Option<Output> {
    if std::env::var_os(CHILD).is_some() {
        return None;
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // test_process forwards explicit removals when reconstructing the environment.
    for (key, _) in std::env::vars_os() {
        command.env_remove(key);
    }
    command
        .args(["--exact", name, "--nocapture"])
        .env("PYTHONPATH", root.join("src"))
        .env(CHILD, "1")
        .env("PYTHONDONTWRITEBYTECODE", "1");
    for key in [
        "PATH",
        "LD_LIBRARY_PATH",
        "TMPDIR",
        "PLANGRAPH_TEST_PG_PYTHONPATH",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    Some(checked_output(&command))
}

/// Require the isolated test to finish without revealing its synthetic DSN.
fn checked_output(command: &Command) -> Output {
    let output = test_process::execute(
        command,
        Instant::now() + Duration::from_secs(120),
        test_process::Streams::Capture,
    )
    .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stdout.contains(MARKER) && !stderr.contains(MARKER),
        "fixture DSN leaked"
    );
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed;"),
        "{stdout}\n{stderr}"
    );
    output
}

/// Keep the runtime loader path while removing the parent's database settings.
#[test]
fn fixture_child_discards_inherited_database_settings() {
    const NAME: &str = "fixture_child_discards_inherited_database_settings";
    const PARENT: &str = "PLANGRAPH_KEEPER_SEND_TIMEOUT_TEST_PARENT";
    const LOADER_MARKER: &str = "/nonexistent/keeper-test-loader";
    let settings = [
        ("PGTARGETSESSIONATTRS", "standby"),
        ("PG_DSN", "synthetic-unused"),
    ];
    if std::env::var_os(CHILD).is_some() {
        for (name, _) in settings {
            assert!(std::env::var_os(name).is_none(), "inherited {name}");
        }
        let loader = std::env::var_os("LD_LIBRARY_PATH").expect("loader path reached child");
        assert!(std::env::split_paths(&loader).any(|path| path == Path::new(LOADER_MARKER)));
    } else if std::env::var_os(PARENT).is_some() {
        isolated(NAME).expect("launch the sanitized child");
    } else {
        let inherited = std::env::var_os("LD_LIBRARY_PATH");
        let loader = std::env::join_paths(
            std::iter::once(PathBuf::from(LOADER_MARKER))
                .chain(inherited.iter().flat_map(std::env::split_paths)),
        )
        .unwrap();
        checked_output(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--nocapture"])
                .env(PARENT, "1")
                .env("LD_LIBRARY_PATH", loader)
                .envs(settings),
        );
    }
}

/// Load Keeper with fixture dependencies and a synthetic application name.
fn packages(py: Python<'_>) -> PyResult<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let extras = std::env::var_os("PLANGRAPH_TEST_PG_PYTHONPATH");
    let version = py.import("sys")?.getattr("version_info")?;
    let (major, minor): (u8, u8) = (
        version.get_item(0)?.extract()?,
        version.get_item(1)?.extract()?,
    );
    let venv = root.join(format!(".venv/lib/python{major}.{minor}/site-packages"));
    let site = py.import("site")?;
    for path in extras.iter().flat_map(std::env::split_paths).chain([venv]) {
        site.call_method1("addsitedir", (path,))?;
    }
    let name = PyCFunction::new_closure(py, None, None, |_, _| MARKER)?;
    py.import("plangraph.keeper.db_pg")?
        .setattr("_application_name", name)
}

/// Install the production bindings, then drive the connection paths before serving.
fn run_probe(
    py: Python<'_>,
    probe: impl for<'a> Fn(Python<'a>) -> PyResult<()> + Send + Sync + 'static,
) -> PyResult<()> {
    let daemon = py.import("plangraph.keeper.daemon")?;
    let run = PyCFunction::new_closure(py, None, None, move |args, _| {
        probe(args.py())?;
        Ok::<_, PyErr>(0)
    })?;
    daemon.setattr("run", run)?;
    let config = py.import("types")?.call_method0("SimpleNamespace")?;
    config.setattr("_data", PyDict::new(py))?;
    let status = plangraph_cli::keeper_policy::run_keeper_daemon(&config, PyDict::new(py).as_any())
        .map_err(pyo3::exceptions::PyRuntimeError::new_err)?;
    assert_eq!(status, 0);
    Ok(())
}

/// Check forwarded options, kernel readback, and completion of the two LISTEN paths.
#[test]
fn every_keeper_postgres_connector_preserves_dsn_override() {
    if let Some(output) = isolated("every_keeper_postgres_connector_preserves_dsn_override") {
        assert!(String::from_utf8_lossy(&output.stderr).contains("tcp_user_timeout_ms=60000"));
        return;
    }
    Python::attach(|py| {
        packages(py)?;
        fixture::verify_connectors(py)
    })
    .unwrap();
}

/// A synthetic transport failure still trips Keeper's native writer-loss handling.
#[test]
fn keeper_writer_loss_signals_fatal_and_reopens() {
    if let Some(output) = isolated("keeper_writer_loss_signals_fatal_and_reopens") {
        assert!(String::from_utf8_lossy(&output.stderr)
            .contains("keeper: fatal: postgres connection lost"));
        return;
    }
    Python::attach(|py| {
        packages(py)?;
        fixture::verify_recovery(py)
    })
    .unwrap();
}

/// Read the socket directory from the disposable cluster's libpq DSN.
fn fixture_socket_dir(dsn: &str) -> PathBuf {
    let parameters: postgres::Config = dsn.parse().expect("fixture DSN");
    let [postgres::config::Host::Unix(directory)] = parameters.get_hosts() else {
        panic!("fixture DSN must select one Unix socket directory");
    };
    directory.clone()
}

/// A hostless libpq URI has a percent-encoded Unix socket path in its query.
#[test]
fn disposable_fixture_dsn_decodes_unix_socket_directory() {
    // test_postgres::socket_dsn encodes every directory byte, including spaces and plus signs.
    let dsn =
        "postgresql://postgres@/keeper?host=%2F%74%6D%70%2F%70%67%6B%65%65%70%65%72%2D%61%20%2B%62";
    assert_eq!(fixture_socket_dir(dsn), Path::new("/tmp/pgkeeper-a +b"));
}
