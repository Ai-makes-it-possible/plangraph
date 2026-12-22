//! Owner-only socket paths and startup diagnostics for spawner fixtures.
use std::{
    cell::Cell,
    fs::{self, File},
    io::{self, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

/// Allocate a private socket directory beneath a disposable fixture root.
pub fn private_socket(root: &Path) -> PathBuf {
    let directory = root.join("mcp");
    pg_worker_core::run::record_io::create_private_dir(&directory)
        .expect("create owner-only fixture socket directory");
    directory.join("sock")
}

/// Keep captured daemon stderr alive until the fixture's final assertion.
pub struct StderrLog {
    path: PathBuf,
    reported: Cell<bool>,
}

impl StderrLog {
    /// Read the log for the startup error and suppress a second copy during unwind.
    fn report(&self) -> String {
        self.reported.set(true);
        match fs::read(&self.path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) => format!("could not read spawner stderr: {error}"),
        }
    }
}

impl Drop for StderrLog {
    fn drop(&mut self) {
        if thread::panicking() && !self.reported.get() {
            let stderr = self.report();
            let _ = writeln!(io::stderr().lock(), "spawner stderr:\n{stderr}");
        }
    }
}

/// Capture stderr in a file so reading diagnostics never waits for the daemon to close a pipe.
pub fn spawn(command: &mut Command, socket: &Path) -> (StderrLog, Child) {
    let path = socket.with_extension("stderr");
    let log = File::create(&path).expect("create spawner log");
    let child = command.stderr(log).spawn().unwrap_or_else(|error| {
        panic!(
            "spawn socket server {}: {error}",
            command.get_program().to_string_lossy()
        )
    });
    let stderr = StderrLog {
        path,
        reported: Cell::new(false),
    };
    (stderr, child)
}

/// Connect by the deadline and report captured daemon stderr on early exit or timeout.
pub fn wait_connect(
    socket: &Path,
    timeout: Duration,
    mut daemon: Option<(&mut Child, &StderrLog)>,
) -> UnixStream {
    let deadline = Instant::now() + timeout;
    loop {
        let error = match UnixStream::connect(socket) {
            Ok(stream) => return stream,
            Err(error) => error,
        };
        let exited = daemon
            .as_mut()
            .is_some_and(|(child, _)| child.try_wait().expect("check spawner status").is_some());
        if exited || Instant::now() >= deadline {
            let stderr = daemon.map(|(_, log)| log.report()).unwrap_or_default();
            panic!(
                "server never listened on {}: {error}\n{stderr}",
                socket.display()
            );
        }
        thread::sleep(Duration::from_millis(25));
    }
}
