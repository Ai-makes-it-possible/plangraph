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
    config
        .connect_timeout(Duration::from_secs(10))
        .connect(NoTls)
}

/// A name no other run uses, for a schema or a database of these tests.
fn own_name() -> String {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    format!("examples_{}_{}", std::process::id(), since.as_nanos())
}

/// Run a `DROP` statement when the test leaves the scope, passed or failed.
struct DropOnExit<'a> {
    server: &'a str,
    statement: String,
}

impl Drop for DropOnExit<'_> {
    fn drop(&mut self) {
        let dropped =
            connect(self.server).and_then(|mut client| client.batch_execute(&self.statement));
        if let Err(error) = dropped {
            // A second panic would abort the run and hide the first one.
            assert!(std::thread::panicking(), "{}: {error}", self.statement);
            eprintln!("{}: {error}", self.statement);
        }
    }
}

/// Run the generator's check in `tree`, in a schema of its own that is dropped on every way out.
fn check_examples(tree: &Path, dsn: &str) {
    let schema = own_name();
    let _cleanup = DropOnExit {
        server: dsn,
        statement: format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
    };
    let mut generator = test_python::command();
    test_postgres::sanitize(&mut generator);
    let out = generator
        .current_dir(tree)
        .args(["tools/split/build_examples.py", "--check"])
        .env("PG_DSN", dsn)
        .env("PG_SCHEMA", &schema)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let used = connect(dsn)
        .unwrap()
        .query_one(
            "SELECT count(*) FROM pg_namespace WHERE nspname = $1",
            &[&schema],
        )
        .unwrap();
    assert_eq!(
        used.get::<_, i64>(0),
        1,
        "the generator did not use {schema}"
    );
}

/// The tracked files of the checkout, copied to a directory a run may change.
fn copy_of_tree() -> (tempfile::TempDir, Vec<String>) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let listing = git_bytes(&root, &["ls-files", "-z"]).unwrap();
    let files: Vec<String> = String::from_utf8(listing)
        .unwrap()
        .split_terminator('\0')
        .map(str::to_owned)
        .collect();
    let copy = tempfile::tempdir().unwrap();
    for path in &files {
        let to = copy.path().join(path);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(&to, fs::read(root.join(path)).unwrap()).unwrap();
    }
    (copy, files)
}

/// Run the generator over a copy of the tree and take its reads from the access times.
#[test]
fn every_file_the_examples_generator_reads_selects_the_postgres_suite() {
    let Some(server) = available() else {
        return;
    };
    let (copy, files) = copy_of_tree();
    // A second, read-only pass: closing a written file can wake a host scanner that reads it.
    for path in &files {
        let unread = FileTimes::new().set_accessed(SystemTime::UNIX_EPOCH);
        let file = File::open(copy.path().join(path)).unwrap();
        file.set_times(unread).unwrap();
    }
    check_examples(copy.path(), &server.dsn);
    let read: Vec<&str> = files
        .iter()
        .map(String::as_str)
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

#[test]
fn a_run_leaves_the_database_with_the_schemas_it_had() {
    let Some(server) = available() else {
        return;
    };
    // A database of its own: in a shared one, other tests create schemas during the run.
    let name = own_name();
    connect(&server.dsn)
        .unwrap()
        .batch_execute(&format!("CREATE DATABASE {name}"))
        .unwrap();
    let _cleanup = DropOnExit {
        server: &server.dsn,
        statement: format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"),
    };
    let separator = match (server.dsn.contains("://"), server.dsn.contains('?')) {
        (false, _) => ' ',
        (true, false) => '?',
        (true, true) => '&',
    };
    let dsn = format!("{}{separator}dbname={name}", server.dsn);
    let schemas = || -> Vec<String> {
        let query = "SELECT nspname::text FROM pg_namespace WHERE nspname !~ '^pg_' ORDER BY 1";
        let rows = connect(&dsn).unwrap().query(query, &[]).unwrap();
        rows.iter().map(|row| row.get(0)).collect()
    };
    let before = schemas();
    let (copy, _) = copy_of_tree();
    check_examples(copy.path(), &dsn);
    assert_eq!(schemas(), before, "after a run");
    // A plan that does not parse stops the generator after it has filled its schema.
    fs::write(copy.path().join("examples/plans/orchard.yaml"), "[\n").unwrap();
    let failed = std::panic::catch_unwind(|| check_examples(copy.path(), &dsn)).unwrap_err();
    let message = failed.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("load_dir"),
        "did not fail in the middle: {message}"
    );
    assert_eq!(schemas(), before, "after a failed run");
}

#[test]
fn a_given_dsn_is_used_and_no_local_server_is_started() {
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
