//! Every tracked file `tools/split/build_examples.py` reads selects the PostgreSQL suite in a pull
//! request. That suite runs this test, so a change of an input also checks the committed examples.
use std::{
    fs::{self, File, FileTimes},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use pg_worker_core::{
    executable_test_support::write_private_executable,
    git::git_bytes,
    test_postgres::{self, Fixture, PSYCOPG_PROBE},
};
use postgres::{Client, Config, NoTls};

use super::test_python;

/// Whether a pull request that changes only `path` runs the PostgreSQL suite.
fn selects_postgres(tree: &Path, path: &str) -> bool {
    let out = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(tree)
        .args(["ci", "select", "--event", "pull_request", "--files", path])
        .env_remove("GITHUB_OUTPUT")
        .env_remove("GITHUB_STEP_SUMMARY")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .any(|line| line == "pytest-postgres=true")
}

/// The database of a run, with the local cluster that serves it if one was started.
struct Database {
    dsn: String,
    _cluster: Option<Fixture>,
}

/// A given DSN is the database to use; a local cluster starts only without one.
fn database(given: Option<String>, tools: Option<PathBuf>) -> Database {
    let cluster = tools.filter(|_| given.is_none()).map(|tools| {
        let deadline = Instant::now() + Duration::from_secs(120);
        Fixture::start(&tools, deadline, |tool| Command::new(tool)).unwrap()
    });
    let dsn = given.unwrap_or_else(|| cluster.as_ref().unwrap().dsn().to_owned());
    Database {
        dsn,
        _cluster: cluster,
    }
}

/// The database this host can test against, or `None` after the skip line.
fn available() -> Option<Database> {
    let given = test_postgres::authorized_dsn();
    let tools = test_postgres::tools(&std::env::var_os("PATH").unwrap_or_default());
    if given.is_none() && tools.is_none() {
        eprintln!("SKIP examples inputs: no local PostgreSQL server tools or test DSN");
        return None;
    }
    let probe = test_python::command()
        .args(["-c", PSYCOPG_PROBE])
        .status()
        .unwrap();
    if !probe.success() {
        assert!(given.is_none(), "psycopg is required for the test DSN");
        eprintln!("SKIP examples inputs: psycopg is unavailable");
        return None;
    }
    Some(database(given, tools))
}

fn connect(dsn: &str) -> Result<Client, postgres::Error> {
    let mut config: Config = dsn.parse()?;
    let mut client = config
        .connect_timeout(Duration::from_secs(10))
        .connect(NoTls)?;
    // A statement, so that the startup options of the DSN stay in force.
    client.batch_execute("SET statement_timeout = '10s'")?;
    Ok(client)
}

/// A schema name no other run uses.
fn own_name() -> String {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    format!("examples_{}_{}", std::process::id(), since.as_nanos())
}

fn schema_exists(dsn: &str, schema: &str) -> bool {
    let query = "SELECT FROM pg_namespace WHERE nspname = $1";
    let rows = connect(dsn).unwrap().query(query, &[&schema]).unwrap();
    !rows.is_empty()
}

/// Drop the named schema when the test leaves the scope, passed or failed.
struct SchemaGuard<'a> {
    server: &'a str,
    schema: &'a str,
}

impl Drop for SchemaGuard<'_> {
    fn drop(&mut self) {
        let statement = format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema);
        let dropped = connect(self.server).and_then(|mut client| client.batch_execute(&statement));
        if let Err(error) = dropped {
            // A second panic would abort the run and hide the first one.
            assert!(std::thread::panicking(), "{statement}: {error}");
            eprintln!("{statement}: {error}");
        }
    }
}

/// Run the generator over a copy of the tree and take its reads from the access times.
pub(crate) fn every_file_the_examples_generator_reads_selects_the_postgres_suite() {
    let Some(server) = available() else {
        return;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let listing = git_bytes(&root, &["ls-files", "-z"]).unwrap();
    let files: Vec<&str> = std::str::from_utf8(&listing)
        .unwrap()
        .split_terminator('\0')
        .collect();
    let copy = tempfile::tempdir().unwrap();
    for path in &files {
        let to = copy.path().join(path);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(&to, fs::read(root.join(path)).unwrap()).unwrap();
    }
    // A second, read-only pass: closing a written file can wake a host scanner that reads it.
    for path in &files {
        let unread = FileTimes::new().set_accessed(SystemTime::UNIX_EPOCH);
        let file = File::open(copy.path().join(path)).unwrap();
        file.set_times(unread).unwrap();
    }
    let schema = own_name();
    {
        let _cleanup = SchemaGuard {
            server: &server.dsn,
            schema: &schema,
        };
        let mut generator = test_python::command();
        test_postgres::sanitize(&mut generator);
        let out = generator
            .current_dir(copy.path())
            .args(["tools/split/build_examples.py", "--check"])
            .env("PG_DSN", &server.dsn)
            .env("PG_SCHEMA", &schema)
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let used = schema_exists(&server.dsn, &schema);
        assert!(used, "the generator did not use {schema}");
    }
    let left = schema_exists(&server.dsn, &schema);
    assert!(!left, "{schema} is left behind");
    let read: Vec<&str> = files
        .iter()
        .copied()
        .filter(|path| {
            let accessed = fs::metadata(copy.path().join(path)).unwrap().accessed();
            accessed.unwrap() != SystemTime::UNIX_EPOCH
        })
        .collect();
    for known in [
        "tools/split/build_examples.py",
        "examples/plans/orchard.yaml",
        "src/plangraph/web/page_template.html",
    ] {
        assert!(
            read.contains(&known),
            "the read of {known} was not recorded"
        );
    }
    let missed: Vec<_> = read
        .iter()
        .filter(|path| !selects_postgres(copy.path(), path))
        .collect();
    assert!(
        missed.is_empty(),
        "would not run the examples check: {missed:?}"
    );
}

pub(crate) fn the_guard_drops_its_schema_passed_or_failed() {
    let Some(server) = available() else {
        return;
    };
    for fails in [false, true] {
        let schema = own_name();
        let run = std::panic::catch_unwind(|| {
            let _cleanup = SchemaGuard {
                server: &server.dsn,
                schema: &schema,
            };
            let create = format!("CREATE SCHEMA {schema}");
            connect(&server.dsn)
                .unwrap()
                .batch_execute(&create)
                .unwrap();
            assert!(schema_exists(&server.dsn, &schema));
            assert!(!fails, "a run that fails");
        });
        let ended = run.err().map(|panic| *panic.downcast::<&str>().unwrap());
        assert_eq!(ended, fails.then_some("a run that fails"));
        assert!(!schema_exists(&server.dsn, &schema));
    }
}

pub(crate) fn a_given_dsn_is_used_and_no_local_server_is_started() {
    let Some(server) = available() else {
        return;
    };
    let tools = tempfile::tempdir().unwrap();
    let marker = tools.path().join("started");
    let stand_in = format!("#!/bin/sh\n: > '{}'\nexit 1\n", marker.display());
    for tool in ["initdb", "postgres", "pg_isready", "createdb"] {
        write_private_executable(tools.path().join(tool), &stand_in);
    }
    let chosen = database(Some(server.dsn.clone()), Some(tools.path().to_owned()));
    assert_eq!(chosen.dsn, server.dsn);
    connect(&chosen.dsn).unwrap();
    assert!(!marker.exists(), "a local server tool was started");
}
