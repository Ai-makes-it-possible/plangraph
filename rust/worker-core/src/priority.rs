//! Operating-system priority of fleet work (D-7489), so a loaded host stays usable: agent runs
//! at nice 10, builds and tests at nice 15, both at I/O best-effort level 7 (below normal on
//! Windows). Priority only ever drops: a higher nice value or an idle I/O class is kept.

use std::{io, process::Command};

/// The `oom_score_adj` of writers, reviews and builds (`deploy/oom-policy.md`): above every
/// session and the Keeper, so memory pressure ends the work first, whatever its program is named.
pub const WORK_OOM_SCORE: i32 = 500;

/// The priority a launch hook gives: production passes [`Class::AGENT`] or [`Class::BUILD`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Class {
    /// The least nice value its processes run at.
    pub nice: i32,
    /// Idle I/O instead of best-effort level 7.
    pub io_idle: bool,
}

impl Class {
    /// A writer, review seat or other agent run.
    pub const AGENT: Self = Self {
        nice: 10,
        io_idle: false,
    };
    /// A build, check or test.
    pub const BUILD: Self = Self {
        nice: 15,
        io_idle: false,
    };
}

impl Default for Class {
    fn default() -> Self {
        Self::AGENT
    }
}

/// Start `command` in `class`; every process it starts inherits the priority. A service the user
/// manager starts inherits nothing and takes [`unit_properties`] instead.
pub fn apply(command: &mut Command, class: Class) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `lower` makes only async-signal-safe system calls and does not allocate.
        unsafe { command.pre_exec(move || lower(class)) };
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = class;
        command.creation_flags(creation_flags());
    }
}

/// `command` in the agent class, for a builder that hands the command on by value.
pub fn agent(mut command: Command) -> Command {
    apply(&mut command, Class::AGENT);
    command
}

/// Move this verb's process into `class`. Call it before the process starts threads or children:
/// on Linux the priority belongs to the calling thread and to what that thread starts.
pub fn enter(class: Class) {
    if let Err(error) = lower(class) {
        eprintln!("priority: the system refused the {class:?} priority: {error}");
    }
}

#[cfg(unix)]
fn lower(class: Class) -> io::Result<()> {
    // Both classes are work: it dies before the sessions that direct it. Raising needs no root.
    #[cfg(target_os = "linux")]
    crate::run::oom::adjust(c"/proc/self/oom_score_adj")?;
    // SAFETY: both calls take plain integers and act on the calling thread.
    if unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) } < class.nice
        && unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, class.nice) } == -1
    {
        return Err(io::Error::last_os_error());
    }
    #[cfg(target_os = "linux")]
    lower_io(class)?;
    Ok(())
}

#[cfg(windows)]
fn lower(_: Class) -> io::Result<()> {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass};
    let flags = creation_flags();
    // SAFETY: the pseudo handle of the current process is always valid.
    if flags != 0 && unsafe { SetPriorityClass(GetCurrentProcess(), flags) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn lower(_: Class) -> io::Result<()> {
    Ok(())
}

/// The creation flag for a caller that assigns its own flag set. Zero for an idle parent: its
/// child then inherits idle instead of being raised to below normal.
#[cfg(windows)]
pub fn creation_flags() -> u32 {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS,
    };
    // SAFETY: the pseudo handle of the current process is always valid.
    if unsafe { GetPriorityClass(GetCurrentProcess()) } == IDLE_PRIORITY_CLASS {
        0
    } else {
        BELOW_NORMAL_PRIORITY_CLASS
    }
}

#[cfg(target_os = "linux")]
const IO_WHO_PROCESS: libc::c_int = 1;
#[cfg(target_os = "linux")]
const IO_CLASS_SHIFT: libc::c_long = 13;
#[cfg(target_os = "linux")]
const IO_BEST_EFFORT: libc::c_long = 2;
#[cfg(target_os = "linux")]
const IO_IDLE: libc::c_long = 3;
#[cfg(target_os = "linux")]
const IO_LEVEL: libc::c_long = 7;

/// The raw I/O priority of process `pid` (0: the calling thread); `None` when unreadable.
#[cfg(target_os = "linux")]
pub fn io_priority(pid: u32) -> Option<libc::c_long> {
    // SAFETY: ioprio_get takes plain integers.
    let value = unsafe { libc::syscall(libc::SYS_ioprio_get, IO_WHO_PROCESS, pid) };
    (value >= 0).then_some(value)
}

/// Whether a raw I/O priority is one a class gives: idle, or best-effort level 7.
#[cfg(target_os = "linux")]
pub fn io_lowered(value: libc::c_long) -> bool {
    let class = value >> IO_CLASS_SHIFT;
    class == IO_IDLE || (class == IO_BEST_EFFORT && value & 7 == IO_LEVEL)
}

#[cfg(target_os = "linux")]
fn io_idle() -> bool {
    io_priority(0).is_some_and(|value| value >> IO_CLASS_SHIFT == IO_IDLE)
}

#[cfg(target_os = "linux")]
fn lower_io(class: Class) -> io::Result<()> {
    let value = if class.io_idle {
        IO_IDLE << IO_CLASS_SHIFT
    } else {
        (IO_BEST_EFFORT << IO_CLASS_SHIFT) | IO_LEVEL
    };
    // SAFETY: ioprio_set takes plain integers and acts on the calling thread.
    if !io_idle() && unsafe { libc::syscall(libc::SYS_ioprio_set, IO_WHO_PROCESS, 0, value) } == -1
    {
        let error = io::Error::last_os_error();
        // A sandbox may filter the call; the nice value still holds and the run must start.
        if !matches!(error.raw_os_error(), Some(libc::EPERM | libc::ENOSYS)) {
            return Err(error);
        }
    }
    Ok(())
}

/// `systemd-run` arguments that put a service into the runs' slice in `class`, never above the
/// caller's own priority and never below the work score.
#[cfg(target_os = "linux")]
pub fn unit_properties(class: Class) -> [String; 9] {
    // SAFETY: getpriority takes plain integers.
    let nice = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) }.max(class.nice);
    let io = if class.io_idle || io_idle() {
        "idle"
    } else {
        "best-effort"
    };
    let score = std::fs::read_to_string("/proc/self/oom_score_adj")
        .ok()
        .and_then(|own| own.trim().parse().ok())
        .map_or(WORK_OOM_SCORE, |own: i32| own.max(WORK_OOM_SCORE));
    [
        "-p".into(),
        format!("Nice={nice}"),
        "-p".into(),
        format!("IOSchedulingClass={io}"),
        "-p".into(),
        format!("IOSchedulingPriority={IO_LEVEL}"),
        "-p".into(),
        format!("OOMScoreAdjust={score}"),
        format!("--slice={}", crate::run::group::RUNS_SLICE),
    ]
}
