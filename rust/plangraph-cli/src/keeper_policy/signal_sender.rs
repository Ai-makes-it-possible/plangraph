//! Say who sent the signal that stops the Keeper, then let the Keeper stop as before.
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Mutex, Once, PoisonError};

const SIGNALS: [libc::c_int; 2] = [libc::SIGTERM, libc::SIGINT];
const COMMAND_CAP: usize = 512;

static WAKE: AtomicI32 = AtomicI32::new(-1);
/// The process that records; a forked child shares the pipe until it executes its program.
static OWNER: AtomicI32 = AtomicI32::new(0);
static PID: AtomicI32 = AtomicI32::new(0);
static UID: AtomicU32 = AtomicU32::new(0);
static LENGTH: AtomicUsize = AtomicUsize::new(0);
static COMMAND: [AtomicU8; COMMAND_CAP] = [const { AtomicU8::new(0) }; COMMAND_CAP];
/// What each signal did before; it happens once the sender is written.
static PREVIOUS: Mutex<[Option<libc::sigaction>; 2]> = Mutex::new([None; 2]);

/// Install the recorder over whatever handles the signals now. Calling it again after another
/// component took the signals records them again and hands them on to that component.
pub(crate) fn record_senders() {
    static START: Once = Once::new();
    START.call_once(start);
    if WAKE.load(Ordering::Relaxed) < 0 {
        return;
    }
    let mut previous = PREVIOUS.lock().unwrap_or_else(PoisonError::into_inner);
    for (signal, kept) in SIGNALS.into_iter().zip(previous.iter_mut()) {
        // SAFETY: a zeroed sigaction with a handler and flags is complete.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handler();
            action.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            let mut old: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(signal, &action, &mut old) == 0 && old.sa_sigaction != handler() {
                *kept = Some(old);
            }
        }
    }
}

fn handler() -> libc::sighandler_t {
    let recorder: unsafe extern "C" fn(libc::c_int, *mut libc::siginfo_t, *mut libc::c_void) =
        record;
    recorder as usize
}

/// Open the pipe the handler writes to and the thread that writes the line.
fn start() {
    let mut ends = [0; 2];
    // SAFETY: `ends` has room for the two descriptors.
    if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
        eprintln!("keeper: the sender of a signal cannot be recorded: no pipe");
        return;
    }
    let [read, write] = ends;
    // SAFETY: both descriptors were just opened; children must not inherit them.
    unsafe {
        libc::fcntl(read, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(write, libc::F_SETFD, libc::FD_CLOEXEC);
    }
    let writer = std::thread::Builder::new()
        .name("signal-sender".into())
        .spawn(move || report(read));
    match writer {
        Ok(_) => {
            OWNER.store(std::process::id() as i32, Ordering::Relaxed);
            WAKE.store(write, Ordering::Relaxed);
        }
        Err(error) => eprintln!("keeper: the sender of a signal cannot be recorded: {error}"),
    }
}

/// Only async-signal-safe calls: the command is read here, while the sender still lives.
unsafe extern "C" fn record(signal: libc::c_int, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
    if libc::getpid() != OWNER.load(Ordering::Relaxed) {
        // A signal to a child must end that child and say nothing about this process.
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
        return;
    }
    let pid = (*info).si_pid();
    PID.store(pid, Ordering::Relaxed);
    UID.store((*info).si_uid(), Ordering::Relaxed);
    let mut path = *b"/proc/0000000000/cmdline\0";
    let mut left = pid.unsigned_abs();
    for digit in path[6..16].iter_mut().rev() {
        *digit = b'0' + (left % 10) as u8;
        left /= 10;
    }
    // Move the digits against the prefix, without the leading zeros.
    let first = path[6..15]
        .iter()
        .take_while(|digit| **digit == b'0')
        .count()
        + 6;
    let length = path.len() - first;
    path.copy_within(first.., 6);
    path[6 + length..].fill(0);
    let file = libc::open(path.as_ptr().cast(), libc::O_RDONLY | libc::O_CLOEXEC);
    let mut command = [0u8; COMMAND_CAP];
    let mut read = 0;
    if file >= 0 {
        read = libc::read(file, command.as_mut_ptr().cast(), COMMAND_CAP).max(0) as usize;
        libc::close(file);
    }
    for (slot, byte) in COMMAND.iter().zip(command) {
        slot.store(byte, Ordering::Relaxed);
    }
    LENGTH.store(read, Ordering::Release);
    let byte = signal as u8;
    libc::write(WAKE.load(Ordering::Relaxed), (&raw const byte).cast(), 1);
}

/// Write one line per delivery, then give the signal back to what handled it before.
fn report(wake: libc::c_int) {
    loop {
        let mut byte = 0u8;
        // SAFETY: the buffer holds the one byte that is asked for.
        match unsafe { libc::read(wake, (&raw mut byte).cast(), 1) } {
            1 => {}
            _ if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {
                continue
            }
            _ => return,
        }
        let signal = libc::c_int::from(byte);
        let length = LENGTH.load(Ordering::Acquire).min(COMMAND_CAP);
        let command: Vec<u8> = COMMAND[..length]
            .iter()
            .map(|byte| match byte.load(Ordering::Relaxed) {
                0 => b' ',
                byte => byte,
            })
            .collect();
        let command = String::from_utf8_lossy(&command);
        let command = match command.trim() {
            "" => "command unknown".to_owned(),
            command => pg_worker_core::redact::redact(command).replace(['\n', '\r'], " "),
        };
        eprintln!(
            "keeper: {} from pid {} uid {}: {command}",
            if signal == libc::SIGINT {
                "SIGINT"
            } else {
                "SIGTERM"
            },
            PID.load(Ordering::Relaxed),
            UID.load(Ordering::Relaxed),
        );
        let previous = PREVIOUS.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = SIGNALS
            .iter()
            .position(|known| *known == signal)
            .and_then(|index| previous[index]);
        if let Some(kept) = kept {
            // SAFETY: `kept` is the action this signal had before; the signal is sent again to
            // this process so that it runs.
            unsafe {
                libc::sigaction(signal, &kept, std::ptr::null_mut());
                libc::kill(libc::getpid(), signal);
            }
        }
    }
}

/// Whether the recorder holds `signal` now.
#[cfg(test)]
pub(crate) fn recording(signal: libc::c_int) -> bool {
    // SAFETY: a null new action only reads the current one.
    unsafe {
        let mut now: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &mut now) == 0 && now.sa_sigaction == handler()
    }
}

#[cfg(test)]
#[path = "signal_sender_tests.rs"]
mod tests;
