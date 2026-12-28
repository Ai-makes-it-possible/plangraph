//! Publish executable test fixtures atomically and retry transient busy execs.

use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

/// Write and sync a temporary file, close it, then publish it as `dir/name`.
pub fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let destination = dir.join(name);
    write_executable(&destination, body);
    destination
}

/// Publish an executable fixture at an existing directory's path.
pub fn write_executable(path: impl AsRef<Path>, body: impl AsRef<[u8]>) {
    publish(path.as_ref(), body.as_ref(), 0o755);
}

/// Publish an executable fixture readable and runnable by its owner only.
#[cfg(unix)]
pub fn write_private_executable(path: impl AsRef<Path>, body: impl AsRef<[u8]>) {
    publish(path.as_ref(), body.as_ref(), 0o700);
}

/// Publish a fixture with an explicit mode for a file-permission test.
#[cfg(unix)]
pub fn write_executable_with_mode(path: impl AsRef<Path>, body: impl AsRef<[u8]>, mode: u32) {
    publish(path.as_ref(), body.as_ref(), mode);
}

/// Set only group and other write bits on an open permission fixture.
#[cfg(unix)]
pub fn set_fixture_write_mode(file: &std::fs::File, write_bits: u32) -> io::Result<()> {
    let mode = file.metadata()?.permissions().mode();
    set_mode(file, (mode & !0o022) | (write_bits & 0o022))
}

/// Apply the fixture mode to its open descriptor.
#[cfg(unix)]
fn set_mode(file: &std::fs::File, mode: u32) -> io::Result<()> {
    file.set_permissions(std::fs::Permissions::from_mode(mode))
}

/// Publish a script that can run without arguments or side effects, and probe its startup.
pub fn write_ready_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    write_ready_executable(&path, body);
    path
}

/// Publish a fixture and retry its first exec until inherited write descriptors are closed.
/// The fixture must be safe to run without arguments. Only startup matters; its exit status
/// can be nonzero.
pub fn write_ready_executable(path: impl AsRef<Path>, body: impl AsRef<[u8]>) {
    let path = path.as_ref();
    write_executable(path, body);
    spawn(
        Command::new(path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    )
    .and_then(|mut child| child.wait())
    .unwrap();
}

/// Spawn a fixture, retrying while a concurrent fork still holds its write descriptor.
pub fn spawn(command: &mut Command) -> io::Result<Child> {
    crate::stall::spawn_retrying(command)
}

#[cfg(target_os = "linux")]
pub mod busy {
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::path::Path;
    use std::process::{Child, Command, Output, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use std::{sync::mpsc, thread};

    const SYNC_ENV: &str = "PG_TEST_DEPLOY_RETRY_SYNC";
    const BUSY: &str = "waiting for busy executable writer\n";
    const RELEASED: [u8; 1] = *b"1";

    /// Keep the write descriptor in a separate process so no concurrent spawn can inherit it.
    pub struct Writer(Child);

    impl Writer {
        pub fn hold(executable: &Path) -> Self {
            let mut writer = Self(
                Command::new("sh")
                    .args([
                        "-c",
                        "exec 3>>\"$1\"\nprintf 'ready\\n'\nread -r release",
                        "writer",
                    ])
                    .arg(executable)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
            let mut ready = String::new();
            BufReader::new(writer.0.stdout.take().unwrap())
                .read_line(&mut ready)
                .unwrap();
            assert_eq!(ready, "ready\n");
            writer
        }

        pub fn release(mut self) {
            writeln!(self.0.stdin.take().unwrap(), "release").unwrap();
            assert!(self.0.wait().unwrap().success());
        }
    }

    impl Drop for Writer {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let _ = self.0.wait();
        }
    }

    /// Run the CLI with an open writer until its retry callback asks for release.
    pub fn run_with_writer(command: Command, executable: &Path) -> Output {
        run_with_writer_then(command, executable, || {})
    }

    /// Like [`run_with_writer`], and call `released` once the release has been sent.
    pub fn run_with_writer_then(
        mut command: Command,
        executable: &Path,
        released: impl FnOnce(),
    ) -> Output {
        let writer = Writer::hold(executable);
        let mut child = command
            .env(SYNC_ENV, "1")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (sent, received) = mpsc::channel();
        let mut stderr = BufReader::new(child.stderr.take().unwrap());
        let drain = thread::spawn(move || {
            let mut first = String::new();
            let _ = sent.send(stderr.read_line(&mut first).map(|_| first));
            let mut rest = Vec::new();
            stderr.read_to_end(&mut rest).unwrap();
            rest
        });
        let notice = received.recv_timeout(Duration::from_secs(10));
        if !matches!(&notice, Ok(Ok(first)) if first == BUSY) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = drain.join();
            panic!("CLI never reached the busy-executable retry: {notice:?}");
        }
        writer.release();
        child.stdin.take().unwrap().write_all(&RELEASED).unwrap();
        released();
        let mut output = child.wait_with_output().unwrap();
        output.stderr = drain.join().unwrap();
        output
    }

    /// Synchronize the retry callback with the integration fixture when it was requested.
    pub(crate) fn wait_for_writer_release() -> bool {
        if std::env::var(SYNC_ENV).as_deref() != Ok("1") {
            return false;
        }
        static ASKED: AtomicBool = AtomicBool::new(false);
        ask_for_release(&ASKED, &mut io::stdin())
    }

    /// Ask on the first retry only: the fixture answers once and closes `input`. A later retry
    /// is a concurrent fork still holding the descriptor, so the caller takes its normal pause.
    fn ask_for_release(asked: &AtomicBool, input: &mut impl Read) -> bool {
        if asked.swap(true, Ordering::Relaxed) {
            return false;
        }
        eprint!("{BUSY}");
        let mut ack = [0];
        input.read_exact(&mut ack).unwrap();
        assert_eq!(ack, RELEASED);
        true
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_second_retry_does_not_read_input() {
            let (asked, mut input) = (AtomicBool::new(false), &RELEASED[..]);
            assert!(ask_for_release(&asked, &mut input));
            assert!(!ask_for_release(&asked, &mut input));
        }
    }
}

/// Publish the complete fixture and set its mode on platforms with Unix permissions.
fn publish(path: &Path, body: &[u8], mode: u32) {
    let (mut file, temporary) = tempfile::NamedTempFile::new_in(path.parent().unwrap())
        .unwrap()
        .into_parts();
    file.write_all(body).unwrap();
    #[cfg(unix)]
    set_mode(&file, mode).unwrap();
    #[cfg(not(unix))]
    let _ = mode;
    file.sync_all().unwrap();
    drop(file);
    temporary.persist(path).unwrap();
}
