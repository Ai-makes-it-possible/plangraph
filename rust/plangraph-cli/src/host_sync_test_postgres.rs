//! Provision the writer-only scratch cluster and scope its connection to one selector.
use std::{ffi::OsString, io, path::Path};

#[cfg(unix)]
use pg_worker_core::{
    host_command,
    run::record_io,
    test_postgres::{
        check_private_file, private_dir, private_file, read_private_file, sanitize, Managed,
        POSTGRES_ENV,
    },
    test_process::{self, Streams},
};
#[cfg(unix)]
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::{
        fs::OpenOptionsExt,
        process::{CommandExt, ExitStatusExt},
    },
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// Create the managed fixture on Unix writer hosts.
pub(super) fn install(home: &Path, project: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return provision(home, project).map_err(io::Error::other);
    #[cfg(not(unix))]
    {
        let _ = (home, project);
        Err(io::Error::other("writer test PostgreSQL needs a Unix host"))
    }
}

/// Start the service or run the explicitly selected test command.
pub(super) fn run(args: &[OsString]) -> i32 {
    #[cfg(unix)]
    let result = (|| {
        let home = super::Env::from_process().home.ok_or("missing_home")?;
        let fixture = Managed::new(&home).map_err(|status| status.label())?;
        match args {
            [flag] if flag == "--serve-writer-test-postgres" => serve(&fixture),
            [flag, separator, command, rest @ ..]
                if flag == "--run-writer-test-postgres" && separator == "--" =>
            {
                select(&fixture, command, rest)
            }
            _ => Err(
                "expected --serve-writer-test-postgres or --run-writer-test-postgres -- COMMAND",
            ),
        }
    })();
    #[cfg(not(unix))]
    let result: Result<i32, &str> = {
        let _ = args;
        Err("writer test PostgreSQL needs a Unix host")
    };
    match result {
        Ok(code) => code,
        Err(reason) => {
            eprintln!("{}: {reason}", pg_worker_core::test_postgres::UNAVAILABLE);
            1
        }
    }
}

/// Acquire the owner-only lock used by installation and every selected run.
#[cfg(unix)]
fn lock(fixture: &Managed) -> io::Result<File> {
    private_dir(&fixture.root)?;
    let path = fixture.root.join("fixture.lock");
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)?;
    check_private_file(&file.metadata()?)?;
    file.lock()?;
    Ok(file)
}

/// Verify ownership of an existing initialized cluster before using it.
#[cfg(unix)]
fn owned_cluster(fixture: &Managed) -> io::Result<()> {
    private_dir(&fixture.data)?;
    for file in [
        "postgresql.conf",
        "pg_hba.conf",
        "pg_ident.conf",
        "postgresql.auto.conf",
    ] {
        private_file(&fixture.data.join(file))?;
    }
    let marker = b"writer-test-postgres-v1\n";
    let version = b"16\n";
    if read_private_file(
        &fixture.data.join(".plangraph-writer-fixture"),
        marker.len(),
    )? != marker
        || read_private_file(&fixture.data.join("PG_VERSION"), version.len())? != version
    {
        return Err(io::Error::other("unknown writer test cluster"));
    }
    Ok(())
}

/// Initialize under a private staging directory and publish only an owned PostgreSQL 16 cluster.
#[cfg(unix)]
fn initialize(fixture: &Managed) -> Result<(), &'static str> {
    match fs::symlink_metadata(&fixture.data) {
        Ok(_) => return owned_cluster(fixture).map_err(|_| "unsafe_cluster"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(_) => return Err("unsafe_cluster"),
    }
    let stage = tempfile::tempdir_in(&fixture.root).map_err(|_| "initialization_failed")?;
    let data = stage.path().join("data");
    record_io::create_private_dir(&data).map_err(|_| "initialization_failed")?;
    complete(
        fixture.command("initdb").arg("-D").arg(&data).args([
            "-U",
            "postgres",
            "--auth-local=trust",
            "--auth-host=reject",
            "--no-instructions",
        ]),
        Duration::from_secs(60),
    )
    .map_err(|_| "initialization_failed")?;
    record_io::atomic_write_private_in_existing_dir(
        &data.join(".plangraph-writer-fixture"),
        b"writer-test-postgres-v1\n",
    )
    .map_err(|_| "initialization_failed")?;
    fs::rename(data, &fixture.data).map_err(|_| "initialization_failed")?;
    owned_cluster(fixture).map_err(|_| "unsafe_cluster")
}

/// Run a provisioning tool with no raw output in diagnostics.
#[cfg(unix)]
fn complete(command: &mut Command, budget: Duration) -> io::Result<()> {
    let out = host_command::capture(command, budget)?;
    if !out.status.success() {
        return Err(io::Error::other("writer test PostgreSQL tool failed"));
    }
    Ok(())
}

/// Prepare directories and atomically publish the assignment after checking the real server.
#[cfg(unix)]
fn provision(home: &Path, project: &Path) -> Result<(), &'static str> {
    let fixture = Managed::new(home).map_err(|status| status.label())?;
    fixture.client(project).map_err(|status| status.label())?;
    let installed = match fixture.read_assignment() {
        Ok(_) => true,
        Err(pg_worker_core::test_postgres::Status::MissingAssignment) => false,
        Err(status) => return Err(status.label()),
    };
    record_io::ensure_private_dir(&fixture.root).map_err(|_| "unsafe_cluster")?;
    let _lock = lock(&fixture).map_err(|_| "lock_unavailable")?;
    record_io::ensure_private_dir(&fixture.socket).map_err(|_| "unsafe_socket")?;
    private_dir(&fixture.socket).map_err(|_| "unsafe_socket")?;
    initialize(&fixture)?;
    match fixture.live() {
        Ok(()) => (),
        Err(pg_worker_core::test_postgres::Status::ConnectionFailed) => rehearse(&fixture)?,
        Err(status) => return Err(status.label()),
    }

    // Recheck under the lock before touching the assignment, including after a concurrent install.
    match fixture.read_assignment() {
        Ok(_) => println!("WRITER_TEST_POSTGRES existing"),
        Err(pg_worker_core::test_postgres::Status::MissingAssignment) if !installed => {
            record_io::atomic_write_private(
                &fixture.assignment,
                format!("{}={}\n", POSTGRES_ENV[0], fixture.dsn()).as_bytes(),
            )
            .map_err(|_| "assignment_publication_failed")?;
            println!("WRITER_TEST_POSTGRES installed");
        }
        Err(status) => return Err(status.label()),
    }
    Ok(())
}

/// An installation-time postmaster, stopped even when verification fails.
#[cfg(unix)]
struct Bootstrap(Child);

#[cfg(unix)]
impl Drop for Bootstrap {
    /// Stop and reap the server while retaining the installation lock.
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_some() {
            return;
        }
        // SAFETY: the child has not been reaped, so this is still its process ID.
        unsafe { libc::kill(self.0.id() as libc::pid_t, libc::SIGINT) };
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if self.0.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Start the provisioned cluster briefly to create or verify the scratch database.
#[cfg(unix)]
fn rehearse(fixture: &Managed) -> Result<(), &'static str> {
    let mut child = Bootstrap(
        fixture
            .server()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "startup_failed")?,
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if child.0.try_wait().map_err(|_| "startup_failed")?.is_some() || Instant::now() >= deadline
        {
            return Err("startup_failed");
        }
        if complete(
            fixture
                .command("pg_isready")
                .arg("-h")
                .arg(&fixture.socket)
                .args(["-U", "postgres", "-d", "postgres"]),
            Duration::from_secs(2),
        )
        .is_ok()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if let Err(status) = fixture.live() {
        if status != pg_worker_core::test_postgres::Status::ConnectionFailed {
            return Err(status.label());
        }
        complete(
            fixture
                .command("createdb")
                .arg("-h")
                .arg(&fixture.socket)
                .args(["-w", "-U", "postgres", "keeper"]),
            Duration::from_secs(10),
        )
        .map_err(|_| "database_creation_failed")?;
    }
    fixture.live().map_err(|status| status.label())
}

/// Replace host-sync with the foreground service process.
#[cfg(unix)]
fn serve(fixture: &Managed) -> Result<i32, &'static str> {
    fixture.read_assignment().map_err(|status| status.label())?;
    owned_cluster(fixture).map_err(|_| "unsafe_cluster")?;
    private_dir(&fixture.root)
        .and_then(|_| private_dir(&fixture.socket))
        .map_err(|_| "unsafe_socket")?;
    println!("WRITER_TEST_POSTGRES starting");
    let _ = fixture
        .server()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .exec();
    Err("startup_failed")
}

/// Capture the selected test in memory and publish only scrubbed output.
#[cfg(unix)]
fn select(fixture: &Managed, program: &OsString, args: &[OsString]) -> Result<i32, &'static str> {
    let project = std::env::current_dir().map_err(|_| "missing_checkout")?;
    fixture.read_assignment().map_err(|status| status.label())?;
    let _lock = lock(fixture).map_err(|_| "lock_unavailable")?;
    let dsn = fixture.connect(&project).map_err(|status| status.label())?;
    let mut command = Command::new(program);
    sanitize(&mut command);
    command.args(args).env(POSTGRES_ENV[0], &dsn);
    test_process::install_signal_handlers().map_err(|_| "selector_signal_setup_failed")?;
    let result = test_process::execute(
        &command,
        Instant::now() + Duration::from_secs(3600),
        Streams::Capture,
    );
    let output = match result {
        Ok(output) => output,
        Err(error) if error.kind() == io::ErrorKind::Interrupted => return Ok(130),
        Err(error) if error.kind() == io::ErrorKind::TimedOut => return Ok(124),
        Err(_) => return Err("selector_execution_failed"),
    };
    let host = fixture.socket.to_string_lossy();
    let encoded = dsn.split_once("?host=").expect("managed socket DSN").1;
    let encoded_socket = regex::RegexBuilder::new(&regex::escape(encoded))
        .case_insensitive(true)
        .unicode(false)
        .build()
        .map_err(|_| "selector_redaction_failed")?;
    let scrub = |bytes: &[u8]| {
        let text = String::from_utf8_lossy(bytes).replace(host.as_ref(), "[redacted]");
        encoded_socket
            .replace_all(&text.replace(&dsn, "[redacted]"), "[redacted]")
            .into_owned()
    };
    io::stdout()
        .write_all(scrub(&output.stdout).as_bytes())
        .map_err(|_| "selector_output_failed")?;
    io::stderr()
        .write_all(scrub(&output.stderr).as_bytes())
        .map_err(|_| "selector_output_failed")?;
    Ok(output
        .status
        .code()
        .unwrap_or_else(|| 128 + output.status.signal().unwrap_or(1)))
}
