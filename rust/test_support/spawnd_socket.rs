//! Owner-only socket paths and startup diagnostics for spawner fixtures.
use std::{
    fs::{self, File},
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

/// Capture diagnostics in a file so a stalled child can be inspected without blocking on a pipe.
pub fn capture_stderr(command: &mut Command, socket: &Path) {
    let log = File::create(socket.with_extension("stderr")).expect("create spawner log");
    command.stderr(log);
}

/// Connect by the deadline and report captured daemon stderr on early exit or timeout.
pub fn wait_connect(socket: &Path, timeout: Duration, mut child: Option<&mut Child>) -> UnixStream {
    let deadline = Instant::now() + timeout;
    loop {
        let error = match UnixStream::connect(socket) {
            Ok(stream) => return stream,
            Err(error) => error,
        };
        let exited = child
            .as_deref_mut()
            .is_some_and(|child| child.try_wait().expect("check spawner status").is_some());
        if exited || Instant::now() >= deadline {
            let stderr = if child.is_some() {
                match fs::read(socket.with_extension("stderr")) {
                    Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                    Err(error) => format!("could not read spawner stderr: {error}"),
                }
            } else {
                String::new()
            };
            panic!(
                "server never listened on {}: {error}\n{stderr}",
                socket.display()
            );
        }
        thread::sleep(Duration::from_millis(25));
    }
}
