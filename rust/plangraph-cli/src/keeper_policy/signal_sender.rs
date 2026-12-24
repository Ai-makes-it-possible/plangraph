//! Say who sent the signal that stops the Keeper, then let the Keeper stop as before.
use std::io::Write;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Mutex, Once, PoisonError};

const SIGNALS: [libc::c_int; 2] = [libc::SIGTERM, libc::SIGINT];
/// The longest process name the kernel keeps, with its newline.
const NAME: usize = 16;
/// Signal, pid, uid and name of one delivery, written to the pipe in one piece.
const RECORD: usize = 1 + 4 + 4 + NAME;

static WAKE: AtomicI32 = AtomicI32::new(-1);
/// The process that records; a forked child shares the pipe until it executes its program.
static OWNER: AtomicI32 = AtomicI32::new(0);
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

/// Only async-signal-safe calls: the sender's name is read here, while it still lives. Its
/// arguments are never read, since they can hold a secret.
unsafe extern "C" fn record(signal: libc::c_int, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
    if libc::getpid() != OWNER.load(Ordering::Relaxed) {
        // A signal to a child must end that child and say nothing about this process.
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
        return;
    }
    let pid = (*info).si_pid();
    let mut path = *b"/proc/0000000000/comm\0";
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
    let mut sent = [0u8; RECORD];
    sent[0] = signal as u8;
    sent[1..5].copy_from_slice(&pid.to_ne_bytes());
    sent[5..9].copy_from_slice(&(*info).si_uid().to_ne_bytes());
    let file = libc::open(path.as_ptr().cast(), libc::O_RDONLY | libc::O_CLOEXEC);
    if file >= 0 {
        libc::read(file, sent[9..].as_mut_ptr().cast(), NAME);
        libc::close(file);
    }
    libc::write(WAKE.load(Ordering::Relaxed), sent.as_ptr().cast(), RECORD);
}

/// Write one line per delivery, then give the signal back to what handled it before.
fn report(wake: libc::c_int) {
    loop {
        let mut sent = [0u8; RECORD];
        // SAFETY: the buffer holds the one record that is asked for.
        let read = unsafe { libc::read(wake, sent.as_mut_ptr().cast(), RECORD) };
        if read != RECORD as isize {
            if read < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
            {
                continue;
            }
            return;
        }
        let signal = libc::c_int::from(sent[0]);
        let number = |at: usize| [sent[at], sent[at + 1], sent[at + 2], sent[at + 3]];
        let name = sent[9..].split(|byte| matches!(byte, 0 | b'\n')).next();
        let name = String::from_utf8_lossy(name.unwrap_or_default());
        let name = match name.trim() {
            "" => "command unknown".to_owned(),
            name => pg_worker_core::redact::redact(name).replace(char::is_control, " "),
        };
        // A closed or full log must not keep the signal from reaching its handler.
        let _ = writeln!(
            std::io::stderr(),
            "keeper: {} from pid {} uid {}: {name}",
            if signal == libc::SIGINT {
                "SIGINT"
            } else {
                "SIGTERM"
            },
            i32::from_ne_bytes(number(1)),
            u32::from_ne_bytes(number(5)),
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

#[cfg(test)]
#[path = "signal_sender_tests.rs"]
mod tests;
