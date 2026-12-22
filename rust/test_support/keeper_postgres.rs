//! Run existing Python Keeper fixtures against a Rust-owned test database.
use pg_worker_core::{
    test_postgres::{self, Fixture, PSYCOPG_PROBE},
    test_process::{self, Streams},
};
use std::{
    env,
    ffi::OsStr,
    ops::{Deref, DerefMut},
    process::Command,
    time::{Duration, Instant},
};

/// Keep the local database alive while callers configure and run the fixture.
pub struct KeeperCommand {
    python: Command,
    _fixture: Option<Fixture>,
}

impl Deref for KeeperCommand {
    type Target = Command;

    fn deref(&self) -> &Command {
        &self.python
    }
}

impl DerefMut for KeeperCommand {
    fn deref_mut(&mut self) -> &mut Command {
        &mut self.python
    }
}

/// Prepare the Python fixture command, or skip when local test dependencies are absent.
pub fn command() -> Option<KeeperCommand> {
    let mut runtime = runtime()?;
    runtime.arg("-c");
    Some(runtime)
}

/// Share the authorized disposable database and validated runtime with native service fixtures.
pub fn runtime() -> Option<KeeperCommand> {
    let authorized = test_postgres::authorized_dsn();
    let mut python = crate::test_python::command();
    let setting = |name| {
        python
            .get_envs()
            .find_map(|(key, value)| (key == name).then_some(value).flatten())
    };
    let tools = if authorized.is_none() && cfg!(unix) {
        test_postgres::tools(setting("PATH").unwrap_or(OsStr::new("")))
    } else {
        None
    };
    if authorized.is_none() && tools.is_none() {
        eprintln!("SKIP keeper fixture: no local PostgreSQL server tools or test DSN");
        return None;
    }
    let python_path = env::join_paths(
        env::var_os("PLANGRAPH_TEST_PG_PYTHONPATH")
            .iter()
            .flat_map(env::split_paths)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .chain(setting("PYTHONPATH").into_iter().flat_map(env::split_paths)),
    )
    .expect("valid Keeper fixture module search path");
    prepare(&mut python, &python_path);
    let mut probe = crate::test_python::command();
    prepare(&mut probe, &python_path);
    probe.args(["-c", PSYCOPG_PROBE]);
    let capture = |command: &Command| {
        test_process::execute(
            command,
            Instant::now() + Duration::from_secs(15),
            Streams::Capture,
        )
        .expect("run Keeper fixture preflight")
    };
    if !capture(&probe).status.success() {
        assert!(authorized.is_none(), "psycopg is required for the test DSN");
        eprintln!("SKIP keeper fixture: psycopg is unavailable");
        return None;
    }
    let fixture = tools.map(|directory| {
        Fixture::start(
            &directory,
            Instant::now() + Duration::from_secs(120),
            |path| Command::new(path),
        )
        .expect("start disposable Keeper database")
    });
    let dsn = authorized
        .as_deref()
        .or_else(|| fixture.as_ref().map(Fixture::dsn))
        .expect("authorized database or disposable fixture");
    let (_, reference) = include_str!("../../tools/pgtest.py")
        .split_once("POSTGRES_REFERENCE_REQUEST = \"\"\"")
        .expect("affected-test PostgreSQL reference request");
    let (reference, _) = reference
        .split_once("\"\"\"")
        .expect("end of reference request");
    let mut probe = crate::test_python::command();
    prepare(&mut probe, &python_path);
    database(&mut probe, dsn);
    probe.args(["-c", reference]);
    assert!(
        capture(&probe).status.success(),
        "Keeper test database preflight failed"
    );
    database(&mut python, dsn);
    Some(KeeperCommand {
        python,
        _fixture: fixture,
    })
}

/// Build a clean interpreter environment for the reference request and the fixture.
fn prepare(command: &mut Command, python_path: &OsStr) {
    test_postgres::sanitize(command);
    command
        .env("PYTHONPATH", python_path)
        .env_remove("PG_SCHEMA");
}

/// Connect only to the explicitly selected or disposable database.
fn database(command: &mut Command, dsn: &str) {
    command
        .env("PG_DSN", dsn)
        .env("PG_KEEPER_BACKEND", "postgres");
}
