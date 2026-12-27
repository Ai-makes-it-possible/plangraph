//! Disposable PostgreSQL clusters for affected runs and Keeper test fixtures.
use crate::test_process::{self as process, executable, Streams};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

/// Environment variables reserved for the selected test database.
pub const POSTGRES_ENV: [&str; 3] = ["PLANGRAPH_TEST_PG_DSN", "PG_DSN", "PG_KEEPER_BACKEND"];
/// Probe the Python client required by Keeper integration tests.
pub const PSYCOPG_PROBE: &str = "import psycopg; from psycopg.conninfo import conninfo_to_dict";

/// Read the explicit opt-in database connection, if set.
pub fn authorized_dsn() -> Option<String> {
    env::var("PLANGRAPH_TEST_PG_DSN")
        .ok()
        .filter(|value| !value.is_empty())
}

/// Remove inherited libpq settings before connecting to an explicit test database.
pub fn sanitize(command: &mut Command) {
    for (key, _) in env::vars_os() {
        let key = key.to_string_lossy();
        if POSTGRES_ENV.contains(&key.as_ref())
            || (key.starts_with("PG") && !key.starts_with("PG_"))
        {
            command.env_remove(key.as_ref());
        }
    }
}

/// Locate a complete PostgreSQL toolchain for a private Unix-socket fixture.
pub fn tools(path: &std::ffi::OsStr) -> Option<PathBuf> {
    find_tools(path, |_| true)
}

/// Locate the first complete toolchain that meets the caller's additional constraints.
fn find_tools(path: &std::ffi::OsStr, accept: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let mut candidates: Vec<_> = env::var_os("PG_BIN")
        .into_iter()
        .map(PathBuf::from)
        .chain(env::split_paths(path))
        .collect();
    for base in [
        "/usr/lib/postgresql",
        "/usr/local/pgsql",
        "/opt/homebrew/opt/postgresql@16",
    ] {
        candidates.push(Path::new(base).join("bin"));
        let mut installed: Vec<_> = fs::read_dir(base)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path().join("bin"))
            .collect();
        installed.sort_unstable_by(|a, b| b.cmp(a));
        candidates.extend(installed);
    }
    candidates
        .into_iter()
        .find(|directory| complete_tools(directory) && accept(directory))
}

/// Check that all server tools used by a private fixture share one directory.
fn complete_tools(directory: &Path) -> bool {
    ["initdb", "postgres", "pg_isready", "createdb"]
        .iter()
        .all(|tool| executable(&directory.join(tool)))
}

/// A PostgreSQL cluster and its private Unix socket, owned by its caller.
pub struct Fixture {
    child: process::Child,
    _root: tempfile::TempDir,
    dsn: String,
}

impl Fixture {
    /// Initialize the private cluster and create its test database within the deadline.
    pub fn start(
        tools: &Path,
        deadline: Instant,
        command: impl Fn(&Path) -> Command,
    ) -> io::Result<Self> {
        let root = tempfile::Builder::new().prefix("pgkeeper-").tempdir()?;
        let data = root.path().join("data");
        let tool = |name| {
            let mut command = command(&tools.join(name));
            sanitize(&mut command);
            command
        };
        let complete = |command: &Command| {
            let output = process::execute(
                command,
                deadline.min(Instant::now() + Duration::from_secs(60)),
                Streams::Capture,
            )?;
            if !output.status.success() {
                return Err(io::Error::other("PostgreSQL fixture tool failed"));
            }
            Ok(())
        };
        complete(
            tool("initdb")
                .arg("-D")
                .arg(&data)
                .args(["-U", "postgres", "--auth=trust"]),
        )?;
        let mut server = tool("postgres");
        socket_server(&mut server, &data, root.path());
        let mut child = process::start(&server, Streams::Capture)?;
        let ready_by = deadline.min(Instant::now() + Duration::from_secs(60));
        loop {
            process::checkpoint(ready_by)?;
            if child.exited()? {
                return Err(io::Error::other("PostgreSQL fixture exited before startup"));
            }
            let result = process::execute(
                tool("pg_isready")
                    .arg("-h")
                    .arg(root.path())
                    .args(["-U", "postgres"]),
                ready_by.min(Instant::now() + Duration::from_secs(5)),
                Streams::Capture,
            )?;
            if result.status.success() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        complete(
            tool("createdb")
                .arg("-h")
                .arg(root.path())
                .args(["-U", "postgres", "keeper"]),
        )?;
        let dsn = socket_dsn(root.path());
        Ok(Self {
            child,
            _root: root,
            dsn,
        })
    }

    /// Borrow the connection string while the temporary cluster is live.
    pub fn dsn(&self) -> &str {
        &self.dsn
    }

    /// Stop and reap the owned cluster before dropping its directory.
    pub fn finish(mut self) -> io::Result<()> {
        self.child.stop().map(|_| ())
    }
}

mod requirements;
pub use requirements::{
    brief_keys, parse_card, request_bit, request_keys, request_repo, Requirements, UNAVAILABLE,
};

mod managed;
#[cfg(unix)]
pub use managed::{check_private_file, private_dir, private_file, read_private_file, Managed};
pub use managed::{local_status, local_status_before, Status};

/// Keep both fixture modes listening only on their private Unix socket.
fn socket_server(command: &mut Command, data: &Path, socket: &Path) {
    command
        .arg("-D")
        .arg(data)
        .args(["-c", "listen_addresses=", "-k"])
        .arg(socket);
}

/// Encode a Unix socket directory as a libpq URI parameter.
fn socket_dsn(socket: &Path) -> String {
    use std::fmt::Write;
    let mut host = String::new();
    for byte in socket.as_os_str().as_encoded_bytes() {
        write!(host, "%{byte:02X}").expect("writing to a string cannot fail");
    }
    format!("postgresql://postgres@/keeper?host={host}")
}
