//! One wrapped command in its own process group, bounded by a deadline.
use std::{
    io::{self, BufRead, Write},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(crate) const TIMED_OUT: i32 = 124;

/// The stop signal the wrapper received, to be passed on to the group.
#[cfg(unix)]
static STOP: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

#[cfg(unix)]
extern "C" fn note(signal: libc::c_int) {
    STOP.store(signal, std::sync::atomic::Ordering::SeqCst);
}

/// The child has its own group, so stop signals no longer reach it unless forwarded.
#[cfg(unix)]
fn catch_stop_signals() {
    for signal in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
        let handler = note as extern "C" fn(libc::c_int) as libc::sighandler_t;
        // SAFETY: the handler only stores to an atomic.
        unsafe {
            if libc::signal(signal, handler) == libc::SIG_IGN {
                libc::signal(signal, libc::SIG_IGN);
            }
        }
    }
}

/// Whether the child ended. On Linux it stays unreaped, so its group id cannot be reused.
fn exited(child: &mut std::process::Child) -> io::Result<bool> {
    #[cfg(target_os = "linux")]
    {
        pg_worker_core::run::group_unix::leader_exited(child)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(child.try_wait()?.is_some())
    }
}

fn signal_group(child: &std::process::Child, signal: i32) {
    #[cfg(unix)]
    // SAFETY: the unreaped child leads the group this process created for it.
    unsafe {
        libc::killpg(child.id() as i32, signal);
    }
    #[cfg(not(unix))]
    let _ = (child, signal);
}

/// Forward stderr line by line and keep the last nonblank one for the failure class.
fn forward(pipe: impl io::Read, last: &Mutex<String>) -> io::Result<()> {
    let mut reader = io::BufReader::new(pipe);
    let mut bytes = Vec::new();
    while reader.read_until(b'\n', &mut bytes)? != 0 {
        io::stderr().write_all(&bytes)?;
        let line = String::from_utf8_lossy(&bytes);
        if !line.trim().is_empty() {
            if let Ok(mut last) = last.lock() {
                *last = line.trim().chars().take(200).collect();
            }
        }
        bytes.clear();
    }
    Ok(())
}

/// Run `cmd` until it ends and its stderr closes, or kill the whole group at the deadline.
pub(crate) fn run(cmd: &[String], deadline: Duration) -> io::Result<(i32, String)> {
    let mut command = Command::new(&cmd[0]);
    command.args(&cmd[1..]).stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        catch_stop_signals();
    }
    let end = Instant::now() + deadline;
    let mut child = command.spawn()?;
    let last = Arc::new(Mutex::new(String::new()));
    let pipe = child.stderr.take().expect("piped stderr");
    let seen = Arc::clone(&last);
    let reader = std::thread::spawn(move || forward(pipe, &seen));
    let line = || last.lock().map(|last| last.clone()).unwrap_or_default();
    loop {
        #[cfg(unix)]
        let stop = STOP.load(std::sync::atomic::Ordering::SeqCst);
        #[cfg(not(unix))]
        let stop = 0;
        if stop != 0 {
            signal_group(&child, stop);
        }
        let done = exited(&mut child)?;
        if done && reader.is_finished() {
            break;
        }
        // A stopped run does not wait for a descendant that ignores the signal.
        if (done && stop != 0) || Instant::now() >= end {
            #[cfg(unix)]
            signal_group(&child, libc::SIGKILL);
            let _ = child.kill();
            let status = child.wait()?;
            if done && stop != 0 {
                return Ok((exit_code(status), line()));
            }
            // The reader is not joined: a process that left the group may still hold the pipe.
            eprintln!(
                "unit-breaker: command timed out after {}s",
                deadline.as_secs()
            );
            return Ok((TIMED_OUT, line()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let status = child.wait()?;
    reader
        .join()
        .map_err(|_| io::Error::other("stderr reader failed"))??;
    Ok((exit_code(status), line()))
}

fn exit_code(status: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(1))
    }
    #[cfg(not(unix))]
    {
        status.code().unwrap_or(1)
    }
}
