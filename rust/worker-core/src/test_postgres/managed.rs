//! Safe, fixed-category observations of the installed writer fixture.
#[cfg(unix)]
use std::env;
use std::path::Path;

/// Result of the writer-local PostgreSQL preflight.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Present,
    MissingTools,
    MissingAssignment,
    UnsafeAssignment,
    ClientUnavailable,
    ConnectionFailed,
}

impl Status {
    /// Fixed category shared by text and JSON readiness.
    pub fn label(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::MissingTools => "missing_tools",
            Self::MissingAssignment => "missing_assignment",
            Self::UnsafeAssignment => "unsafe_assignment",
            Self::ClientUnavailable => "client_unavailable",
            Self::ConnectionFailed => "connection_failed",
        }
    }
}

/// Probe the same local fixture and interpreter used by the selector.
pub fn local_status(project: &Path) -> Status {
    #[cfg(unix)]
    if let Some(home) = env::var_os("HOME").filter(|home| !home.is_empty()) {
        return Managed::new(home.as_ref())
            .and_then(|fixture| fixture.connect(project))
            .map_or_else(|status| status, |_| Status::Present);
    }
    let _ = project;
    Status::MissingAssignment
}

#[cfg(unix)]
pub use unix::{private_dir, private_file, Managed};

#[cfg(unix)]
mod unix {
    use super::{env, Path, Status};
    use crate::{host_command, test_postgres as shared, test_process::executable};
    use std::{
        fs::{self, Metadata},
        io,
        os::unix::fs::MetadataExt,
        path::PathBuf,
        process::Command,
        time::Duration,
    };

    /// Exclusive writer fixture paths under the writer's home.
    pub struct Managed {
        pub root: PathBuf,
        pub data: PathBuf,
        pub socket: PathBuf,
        pub assignment: PathBuf,
        pub tools: PathBuf,
    }

    /// Check ownership and mode without following a symlink.
    fn private(path: &Path, valid: impl FnOnce(&Metadata) -> bool) -> io::Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        // SAFETY: geteuid has no preconditions.
        if metadata.uid() != unsafe { libc::geteuid() } || !valid(&metadata) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unsafe writer fixture path",
            ));
        }
        Ok(())
    }

    /// Verify a dedicated owner-only directory.
    pub fn private_dir(path: &Path) -> io::Result<()> {
        private(path, |meta| meta.is_dir() && meta.mode() & 0o7777 == 0o700)
    }

    /// Verify an owner-only regular file with no other hard links.
    pub fn private_file(path: &Path) -> io::Result<()> {
        private(path, |meta| {
            meta.is_file() && meta.mode() & 0o7777 == 0o600 && meta.nlink() == 1
        })
    }

    impl Managed {
        /// Resolve the isolated layout and PostgreSQL 16 tools before touching state.
        pub fn new(home: &Path) -> Result<Self, Status> {
            if !home.is_absolute() {
                return Err(Status::UnsafeAssignment);
            }
            private(home, |meta| meta.is_dir() && meta.mode() & 0o022 == 0)
                .map_err(|_| Status::UnsafeAssignment)?;
            let path = env::var_os("PATH").unwrap_or_default();
            let tools = shared::find_tools(&path, |directory| {
                executable(&directory.join("psql"))
                    && host_command::capture(
                        Command::new(directory.join("initdb")).arg("--version"),
                        Duration::from_secs(2),
                    )
                    .is_ok_and(|output| {
                        output.status.success()
                            && String::from_utf8_lossy(&output.stdout)
                                .split_whitespace()
                                .nth(2)
                                .is_some_and(|version| version.split('.').next() == Some("16"))
                    })
            })
            .ok_or(Status::MissingTools)?;
            let root = home.join(".local/state/plangraph/writer-test-postgres");
            let assignment = home.join(".config/plangraph/writer-test-postgres.env");
            // Existing parent components must stay within the writer's home.
            for leaf in [&root, &assignment] {
                for parent in leaf
                    .ancestors()
                    .skip(1)
                    .take_while(|parent| *parent != home)
                {
                    match fs::symlink_metadata(parent) {
                        Ok(meta)
                            if meta.is_dir()
                                && meta.uid() == unsafe { libc::geteuid() }
                                && meta.mode() & 0o022 == 0 => {}
                        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                        _ => return Err(Status::UnsafeAssignment),
                    }
                }
            }
            Ok(Self {
                data: root.join("data"),
                socket: root.join("socket"),
                root,
                assignment,
                tools,
            })
        }

        /// Build the one connection string authorized for this fixture.
        pub fn dsn(&self) -> String {
            shared::socket_dsn(&self.socket)
        }

        /// Read the dedicated assignment after verifying identity and mode.
        pub fn read_assignment(&self) -> Result<String, Status> {
            private_file(&self.assignment).map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => Status::MissingAssignment,
                _ => Status::UnsafeAssignment,
            })?;
            let dsn = self.dsn();
            let assignment = format!("{}={dsn}\n", shared::POSTGRES_ENV[0]);
            if fs::metadata(&self.assignment).map(|m| m.len()).ok() != Some(assignment.len() as u64)
                || fs::read(&self.assignment).ok().as_deref() != Some(assignment.as_bytes())
            {
                return Err(Status::UnsafeAssignment);
            }
            Ok(dsn)
        }

        /// Use the test checkout's interpreter, with the standard system fallback.
        pub fn client(&self, project: &Path) -> Result<(), Status> {
            let local = project.join(".venv/bin/python");
            let python = if local.is_file() {
                local
            } else {
                let path = env::var_os("PATH").unwrap_or_default();
                let inherited =
                    env::var_os("VIRTUAL_ENV").map(|dir| PathBuf::from(dir).join("bin"));
                env::split_paths(&path)
                    .filter(|dir| {
                        dir.is_absolute()
                            && Some(dir) != inherited.as_ref()
                            && !dir
                                .parent()
                                .is_some_and(|parent| parent.join("pyvenv.cfg").is_file())
                    })
                    .map(|dir| dir.join("python3"))
                    .find(|python| executable(python))
                    .ok_or(Status::ClientUnavailable)?
            };
            let mut command = Command::new(python);
            shared::sanitize(&mut command);
            let extra = env::var_os("PLANGRAPH_TEST_PG_PYTHONPATH").unwrap_or_default();
            let python_path = env::join_paths(
                env::split_paths(&extra)
                    .filter(|entry| !entry.as_os_str().is_empty())
                    .chain(std::iter::once(project.join("src"))),
            )
            .map_err(|_| Status::ClientUnavailable)?;
            command
                .env("PYTHONPATH", python_path)
                .env_remove("PYTHONHOME")
                .env_remove("VIRTUAL_ENV")
                .args(["-c", shared::PSYCOPG_PROBE]);
            host_command::capture(&mut command, Duration::from_secs(5))
                .ok()
                .filter(|out| out.status.success())
                .ok_or(Status::ClientUnavailable)?;
            Ok(())
        }

        /// Invoke a fixture tool with inherited libpq routing removed.
        pub fn command(&self, tool: &str) -> Command {
            let mut command = Command::new(self.tools.join(tool));
            shared::sanitize(&mut command);
            command.env("PGPORT", "5432");
            command
        }

        /// Start the dedicated foreground postmaster on the private Unix socket.
        pub fn server(&self) -> Command {
            let mut command = self.command("postgres");
            shared::socket_server(&mut command, &self.data, &self.socket);
            command
        }

        /// Make a bounded query over the expected socket and verify the database and data directory.
        pub fn live(&self) -> bool {
            if [&self.root, &self.data, &self.socket]
                .into_iter()
                .any(|p| private_dir(p).is_err())
            {
                return false;
            }
            host_command::capture(
                self.command("psql")
                    .arg("-h").arg(&self.socket)
                    .args(["-XAtw", "-U", "postgres", "-d", "keeper", "-c",
                        "SELECT current_setting('data_directory') WHERE current_database() = 'keeper' AND inet_server_addr() IS NULL"]),
                Duration::from_secs(3),
            ).is_ok_and(|out| out.status.success()
                && out.stdout.strip_suffix(b"\n") == Some(self.data.as_os_str().as_encoded_bytes()))
        }

        /// Authorize the child environment only after all readiness checks pass.
        pub fn connect(&self, project: &Path) -> Result<String, Status> {
            let dsn = self.read_assignment()?;
            self.client(project)?;
            self.live().then_some(dsn).ok_or(Status::ConnectionFailed)
        }
    }
}
