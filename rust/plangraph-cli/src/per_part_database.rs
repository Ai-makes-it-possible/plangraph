//! Own the disposable PostgreSQL schema used by one rendered-examples check.

use super::EXAMPLES;
use pg_worker_core::{
    host_command,
    test_postgres::{self, Fixture},
};
use std::{
    path::PathBuf,
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const CLIENT_DEADLINE: Duration = Duration::from_secs(15);

/// Find PostgreSQL's private-cluster tools on this Unix host.
pub(super) fn server_tools() -> Option<PathBuf> {
    test_postgres::tools(&std::env::var_os("PATH").unwrap_or_default())
}

/// Check for the libpq client that will connect with the authorized DSN.
pub(super) fn psql_available() -> bool {
    host_command::capture(
        Command::new("psql").arg("--version"),
        Duration::from_secs(5),
    )
    .is_ok_and(|output| output.status.success())
}

/// Point the libpq client at the same server, TLS policy and connection options as psycopg.
fn psql(dsn: &str) -> Command {
    let mut command = Command::new("psql");
    test_postgres::sanitize(&mut command);
    command.args([
        "-d",
        dsn,
        "--no-psqlrc",
        "--no-password",
        "--set",
        "ON_ERROR_STOP=1",
    ]);
    command
}

/// A connection or statement failure is identified without printing the DSN or server credentials.
fn execute(command: &mut Command) -> bool {
    host_command::capture(command, CLIENT_DEADLINE).is_ok_and(|output| output.status.success())
}

/// A private cluster disappears with its directory. An authorized server needs explicit schema cleanup.
pub(crate) struct Database {
    given: Option<String>,
    schema: String,
    _cluster: Option<Fixture>,
}

impl Database {
    /// Sanitize inherited routing and prepare a disposable schema on a reachable test database.
    pub(crate) fn open(command: &mut Command) -> Result<Self, &'static str> {
        test_postgres::sanitize(command);
        let given = test_postgres::authorized_dsn();
        let cluster = if let Some(dsn) = &given {
            if !execute(psql(dsn).args(["--command", "SELECT 1"])) {
                return Err("cannot connect to the authorized PostgreSQL test database");
            }
            None
        } else {
            let tools = server_tools().ok_or("no PostgreSQL server tools")?;
            let deadline = Instant::now() + Duration::from_secs(120);
            Some(
                Fixture::start(&tools, deadline, |tool| Command::new(tool)).map_err(|error| {
                    eprintln!("{EXAMPLES}: no private PostgreSQL: {error}");
                    "cannot start the private PostgreSQL test database"
                })?,
            )
        };
        let dsn = given
            .as_deref()
            .or_else(|| cluster.as_ref().map(Fixture::dsn))
            .ok_or("no PostgreSQL test database")?;
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let schema = format!("examples_{}_{}", std::process::id(), since.as_nanos());
        command.env("PG_DSN", dsn).env("PG_SCHEMA", &schema);
        Ok(Self {
            given,
            schema,
            _cluster: cluster,
        })
    }

    /// Remove the schema before recording proof. Bound both the statement and the client process.
    pub(crate) fn cleanup(mut self) -> Result<(), String> {
        let Some(dsn) = self.given.take() else {
            return Ok(());
        };
        if self.drop_schema(&dsn) {
            Ok(())
        } else {
            Err(format!(
                "{EXAMPLES}: could not clean up schema {}",
                self.schema
            ))
        }
    }

    /// Set the timeout in the same session before issuing the schema drop.
    fn drop_schema(&self, dsn: &str) -> bool {
        execute(psql(dsn).args([
            "--command",
            "SET statement_timeout = '5s'",
            "--command",
            &format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema),
        ]))
    }
}

impl Drop for Database {
    /// Attempt cleanup if execution exits before collecting the cleanup result.
    fn drop(&mut self) {
        if let Some(dsn) = &self.given {
            if !self.drop_schema(dsn) {
                eprintln!("{EXAMPLES}: could not clean up schema {}", self.schema);
            }
        }
    }
}
