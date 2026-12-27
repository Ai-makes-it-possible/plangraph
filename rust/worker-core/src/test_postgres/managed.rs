//! Safe, fixed-category observations of the installed writer fixture.
#[cfg(unix)]
use std::env;
use std::{path::Path, time::Instant};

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
    local_status_before(project, None)
}

/// Probe the local fixture within the caller's remaining admission budget.
pub fn local_status_before(project: &Path, deadline: Option<Instant>) -> Status {
    #[cfg(unix)]
    if let Some(home) = env::var_os("HOME").filter(|home| !home.is_empty()) {
        return Managed::new_before(home.as_ref(), deadline)
            .and_then(|fixture| fixture.connect_before(project, deadline))
            .map_or_else(|status| status, |_| Status::Present);
    }
    let _ = (project, deadline);
    Status::MissingAssignment
}

#[cfg(unix)]
pub use unix::{check_private_file, private_dir, private_file, read_private_file, Managed};

#[cfg(unix)]
mod unix {
    use super::{env, Path, Status};
    use crate::{host_command, test_postgres as shared, test_process::executable};
    use std::{
        fs::{self, Metadata, OpenOptions},
        io::{self, Read},
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        path::PathBuf,
        process::Command,
        time::{Duration, Instant},
    };

    /// Exclusive writer fixture paths under the writer's home.
    pub struct Managed {
        pub root: PathBuf,
        pub data: PathBuf,
        pub socket: PathBuf,
        pub assignment: PathBuf,
        pub tools: PathBuf,
    }

    /// Compare file metadata to the current account without following its path again.
    fn owned(metadata: &Metadata) -> bool {
        // SAFETY: geteuid has no preconditions.
        metadata.uid() == unsafe { libc::geteuid() }
    }

    /// Check ownership and mode without following a symlink.
    fn private(path: &Path, valid: impl FnOnce(&Metadata) -> bool) -> io::Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        if !owned(&metadata) || !valid(&metadata) {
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
        check_private_file(&fs::symlink_metadata(path)?)
    }

    /// Validate a private file from the metadata of the descriptor that will be used.
    pub fn check_private_file(meta: &Metadata) -> io::Result<()> {
        if !owned(meta) || !meta.is_file() || meta.mode() & 0o7777 != 0o600 || meta.nlink() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unsafe writer fixture file",
            ));
        }
        Ok(())
    }

    /// Read a bounded private file without following links or blocking on a special file.
    pub fn read_private_file(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let metadata = file.metadata()?;
        check_private_file(&metadata)?;
        if metadata.len() > limit as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "oversized writer fixture file",
            ));
        }
        let mut bytes = Vec::with_capacity(limit);
        file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "oversized writer fixture file",
            ));
        }
        Ok(bytes)
    }

    impl Managed {
        /// Resolve the isolated layout and PostgreSQL 16 tools before touching state.
        pub fn new(home: &Path) -> Result<Self, Status> {
            Self::new_before(home, None)
        }

        /// Resolve the fixture layout within the remaining launch budget.
        pub(super) fn new_before(home: &Path, deadline: Option<Instant>) -> Result<Self, Status> {
            if !home.is_absolute() {
                return Err(Status::UnsafeAssignment);
            }
            private(home, |meta| meta.is_dir() && meta.mode() & 0o022 == 0)
                .map_err(|_| Status::UnsafeAssignment)?;
            let path = env::var_os("PATH").unwrap_or_default();
            let compatible = |directory: &Path| {
                executable(&directory.join("psql"))
                    && host_command::capture_before(
                        Command::new(directory.join("initdb")).arg("--version"),
                        Duration::from_secs(2),
                        deadline,
                    )
                    .is_ok_and(|output| {
                        output.status.success()
                            && String::from_utf8_lossy(&output.stdout)
                                .split_whitespace()
                                .nth(2)
                                .is_some_and(|version| version.split('.').next() == Some("16"))
                    })
            };
            let tools = match env::var_os("PG_BIN").filter(|path| !path.is_empty()) {
                Some(directory) => Some(PathBuf::from(directory))
                    .filter(|path| shared::complete_tools(path) && compatible(path)),
                None => shared::find_tools(&path, compatible),
            }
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
                        Ok(meta) if meta.is_dir() && owned(&meta) && meta.mode() & 0o022 == 0 => {}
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
            let dsn = self.dsn();
            let assignment = format!("{}={dsn}\n", shared::POSTGRES_ENV[0]);
            let bytes =
                read_private_file(&self.assignment, assignment.len()).map_err(
                    |error| match error.kind() {
                        io::ErrorKind::NotFound => Status::MissingAssignment,
                        _ => Status::UnsafeAssignment,
                    },
                )?;
            if bytes != assignment.as_bytes() {
                return Err(Status::UnsafeAssignment);
            }
            Ok(dsn)
        }

        /// Use the test checkout's interpreter, with the standard system fallback.
        pub fn client(&self, project: &Path) -> Result<(), Status> {
            self.client_before(project, None)
        }

        /// Verify the selected interpreter within the remaining launch budget.
        fn client_before(&self, project: &Path, deadline: Option<Instant>) -> Result<(), Status> {
            let local = project.join(".venv/bin/python");
            let python = if executable(&local) {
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
            host_command::capture_before(&mut command, Duration::from_secs(5), deadline)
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
        pub fn live(&self) -> Result<(), Status> {
            self.live_before(None)
        }

        /// Check the fixture socket within the remaining launch budget.
        fn live_before(&self, deadline: Option<Instant>) -> Result<(), Status> {
            for path in [&self.root, &self.data, &self.socket] {
                private_dir(path).map_err(|error| match error.kind() {
                    io::ErrorKind::NotFound => Status::ConnectionFailed,
                    _ => Status::UnsafeAssignment,
                })?;
            }
            host_command::capture_before(
                self.command("psql")
                    .arg("-h").arg(&self.socket)
                    .args(["-XAtw", "-U", "postgres", "-d", "keeper", "-c",
                        "SELECT current_setting('data_directory') WHERE current_database() = 'keeper' AND inet_server_addr() IS NULL"]),
                Duration::from_secs(3),
                deadline,
            ).ok().filter(|out| out.status.success()
                && out.stdout.strip_suffix(b"\n") == Some(self.data.as_os_str().as_encoded_bytes()))
                .map(|_| ()).ok_or(Status::ConnectionFailed)
        }

        /// Authorize the child environment only after all readiness checks pass.
        pub fn connect(&self, project: &Path) -> Result<String, Status> {
            self.connect_before(project, None)
        }

        /// Authorize fixture access within the same budget as its discovery.
        pub(super) fn connect_before(
            &self,
            project: &Path,
            deadline: Option<Instant>,
        ) -> Result<String, Status> {
            let dsn = self.read_assignment()?;
            self.client_before(project, deadline)?;
            self.live_before(deadline)?;
            Ok(dsn)
        }
    }
}
