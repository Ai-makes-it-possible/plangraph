//! Same-bitness Windows process inventory. Keep a process handle through the
//! observation and stop so a recycled PID cannot select another process.
use super::{sweep, Process, Report, Shape, JOURNAL_NAME, MIN_AGE_SECONDS};
#[path = "parameters.rs"]
mod parameters;
use crate::{
    cleanup_policy::{enclosing_repo, site_state, Policy},
    run::record_io::append_private,
};
use parameters::parameters;
use std::{
    ffi::c_void,
    io,
    mem::{size_of, zeroed},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, FILETIME, HANDLE,
        INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        RemoteDesktop::ProcessIdToSessionId,
        SystemInformation::GetSystemTimeAsFileTime,
        Threading::{
            GetCurrentProcessId, GetProcessTimes, OpenProcess, TerminateProcess,
            WaitForSingleObject, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, PROCESS_VM_READ,
        },
    },
};

#[repr(C)]
struct BasicInformation {
    status: usize,
    peb: usize,
    affinity: usize,
    priority: usize,
    pid: usize,
    parent: usize,
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQueryInformationProcess(
        process: HANDLE,
        class: u32,
        output: *mut c_void,
        length: u32,
        written: *mut u32,
    ) -> i32;
}

struct Handle(HANDLE);

impl Handle {
    /// Take ownership of a valid Win32 handle.
    fn new(raw: HANDLE) -> io::Result<Self> {
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the handle.
        unsafe { CloseHandle(self.0) };
    }
}

struct Candidate {
    handle: Handle,
    row: Process,
    parent: u32,
    cwd: PathBuf,
    sampled_cpu: u64,
}

/// Take an inventory and write the latest report, scheduled sample and stop attempts.
pub(super) fn run(apply: bool) -> io::Result<Report> {
    let policy = Policy::load()?;
    let report_dir = site_state()?.join("watchdog");
    let journal = report_dir.join(JOURNAL_NAME);
    let mut candidates: Vec<_> = keepalives()?
        .into_iter()
        .filter_map(|(pid, shape)| inspect(pid, shape, &policy))
        .collect();
    if !candidates.is_empty() {
        std::thread::sleep(Duration::from_millis(250));
    }
    candidates.retain_mut(|candidate| {
        let Some((_, current)) = times(&candidate.handle) else {
            return false;
        };
        candidate.row.cpu_ticks = current.saturating_sub(candidate.sampled_cpu);
        candidate.sampled_cpu = current;
        true
    });
    let mut candidates = candidates
        .into_iter()
        .map(|candidate| (candidate.row.pid, candidate))
        .collect::<std::collections::BTreeMap<_, _>>();
    let rows: Vec<_> = candidates.values().map(|candidate| candidate.row).collect();
    let mut journal_error = None;
    let observed_at = chrono::Utc::now();
    let report = sweep(rows, |row| {
        if !apply || journal_error.is_some() {
            return false;
        }
        let candidate = candidates
            .remove(&row.pid)
            .expect("candidate from snapshot");
        if !parent_gone(candidate.parent)
            || parameters(&candidate.handle) != Some((candidate.cwd.clone(), row.shape))
            || !unprotected(&policy, &candidate.cwd)
        {
            return false;
        }
        let record = |event| {
            let mut bytes = serde_json::to_vec(&serde_json::json!({
                "event": event, "pid": row.pid, "age_seconds": row.age_seconds,
                "command": row.shape.command(), "time": chrono::Utc::now().to_rfc3339(),
            }))?;
            bytes.push(b'\n');
            append_private(&journal, &bytes)
        };
        if let Err(error) = record("stop-request") {
            journal_error = Some(error);
            return false;
        }
        let idle = times(&candidate.handle)
            .is_some_and(|(_, cpu_ticks)| cpu_ticks == candidate.sampled_cpu);
        // SAFETY: the handle identifies the process sampled above even if its PID was reused.
        let stopped = idle && unsafe { TerminateProcess(candidate.handle.0, 1) != 0 };
        let event = match (idle, stopped) {
            (false, _) => "stop-skipped",
            (_, true) => "stopped",
            (_, false) => "stop-failed",
        };
        if let Err(error) = record(event) {
            journal_error = Some(error);
        }
        stopped
    });
    report.publish(&report_dir, observed_at, apply && journal_error.is_none())?;
    if let Some(error) = journal_error {
        return Err(error);
    }
    Ok(report)
}

/// Map the shared process snapshot to the recognized keepalive images.
fn keepalives() -> io::Result<Vec<(u32, Shape)>> {
    processes(|entry| {
        let len = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        Shape::image(&String::from_utf16_lossy(&entry.szExeFile[..len]))
            .map(|shape| (entry.th32ProcessID, shape))
    })
}

/// Collect matching process rows, distinguishing the end of the snapshot from failure.
fn processes<T>(mut row: impl FnMut(&PROCESSENTRY32W) -> Option<T>) -> io::Result<Vec<T>> {
    // SAFETY: Toolhelp initializes the supplied process structure when its size is set.
    unsafe {
        let snapshot = Handle::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0))?;
        let mut entry: PROCESSENTRY32W = zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut present = Process32FirstW(snapshot.0, &mut entry);
        let mut rows = Vec::new();
        while present != 0 {
            rows.extend(row(&entry));
            present = Process32NextW(snapshot.0, &mut entry);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
            Ok(rows)
        } else {
            Err(error)
        }
    }
}

/// Refresh working-directory evidence before reclaiming a Windows checkout.
pub fn checkout_in_use(path: &Path, end: Instant) -> io::Result<bool> {
    let path = path.canonicalize()?;
    // SAFETY: reading this process's ID has no side effects.
    let own_session = session(unsafe { GetCurrentProcessId() })
        .ok_or_else(|| io::Error::other("Windows process session unavailable"))?;
    let mut incomplete = false;
    for pid in processes(|entry| (entry.th32ProcessID != 0).then_some(entry.th32ProcessID))? {
        if Instant::now() >= end {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Windows process inventory exceeded its deadline",
            ));
        }
        // SAFETY: the handle is used only for observation and closed by Handle.
        let handle = Handle::new(unsafe {
            OpenProcess(
                PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        });
        let cwd = match handle {
            Ok(handle) => {
                // SAFETY: zero timeout checks whether the held process has exited.
                if unsafe { WaitForSingleObject(handle.0, 0) } == WAIT_OBJECT_0 {
                    continue;
                }
                parameters::cwd(&handle)
            }
            Err(error) if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => continue,
            Err(_) => None,
        };
        match cwd {
            Some(cwd)
                if cwd.starts_with(&path)
                    || cwd.canonicalize().is_ok_and(|cwd| cwd.starts_with(&path)) =>
            {
                return Ok(true)
            }
            Some(_) => {}
            None if session(pid) == Some(own_session) => incomplete = true,
            None => {}
        }
    }
    if incomplete {
        Err(io::Error::other(
            "Windows process working directory unavailable",
        ))
    } else {
        Ok(false)
    }
}

/// Identify the Windows session of a live process when available.
fn session(pid: u32) -> Option<u32> {
    let mut id = 0;
    // SAFETY: id is a writable DWORD for the duration of the call.
    (unsafe { ProcessIdToSessionId(pid, &mut id) } != 0).then_some(id)
}

/// Inspect one candidate, failing closed when its age, executable or cwd cannot be verified.
fn inspect(pid: u32, expected: Shape, policy: &Policy) -> Option<Candidate> {
    // SAFETY: the process has not been modified. OpenProcess returns an owned handle.
    let handle = Handle::new(unsafe {
        OpenProcess(
            PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | PROCESS_TERMINATE,
            0,
            pid,
        )
    })
    .ok()?;
    let (created, cpu_ticks) = times(&handle)?;
    let mut now = FILETIME::default();
    // SAFETY: GetSystemTimeAsFileTime writes to the supplied initialized object.
    unsafe { GetSystemTimeAsFileTime(&mut now) };
    let age_seconds = filetime(now).checked_sub(created)? / 10_000_000;
    if age_seconds < MIN_AGE_SECONDS {
        return None;
    }
    let parent = basic(&handle)?.parent.try_into().ok()?;
    if !parent_gone(parent) {
        return None;
    }
    let (cwd, shape) = parameters(&handle)?;
    if expected != shape || !unprotected(policy, &cwd) {
        return None;
    }
    let mut memory = PROCESS_MEMORY_COUNTERS::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: the buffer is writable for size bytes and the process handle is live.
    if unsafe { GetProcessMemoryInfo(handle.0, &mut memory, size) } == 0 {
        return None;
    }
    Some(Candidate {
        handle,
        row: Process {
            pid,
            age_seconds,
            cpu_ticks,
            shape,
            resident_bytes: memory.WorkingSetSize as u64,
            unprotected: true,
            parent_gone: true,
        },
        parent,
        cwd,
        sampled_cpu: cpu_ticks,
    })
}

/// A denied or ambiguous parent observation is treated as live.
fn parent_gone(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: opening a process for synchronization does not modify it.
    match Handle::new(unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    }) {
        // SAFETY: a zero timeout queries the signaled state without blocking.
        Ok(handle) => unsafe { WaitForSingleObject(handle.0, 0) == WAIT_OBJECT_0 },
        Err(error) => error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32),
    }
}

/// Resolve checkout ownership through the same policy used by other cleaners.
fn unprotected(policy: &Policy, cwd: &Path) -> bool {
    if !cwd.is_absolute() || !cwd.is_dir() {
        return false;
    }
    let Ok(real_cwd) = cwd.canonicalize() else {
        return false;
    };
    let paths = [cwd, real_cwd.as_path()];
    paths.iter().copied().all(|path| {
        !policy.protects_path(path)
            && enclosing_repo(path)
                .and_then(|repo| repo.map(|root| policy.protects_repo(root)).transpose())
                .is_ok_and(|protected| !protected.unwrap_or(false))
    })
}

/// Read creation and total CPU time in 100 ns ticks.
fn times(handle: &Handle) -> Option<(u64, u64)> {
    let [mut created, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the four output buffers are distinct and writable.
    let ok = unsafe { GetProcessTimes(handle.0, &mut created, &mut exit, &mut kernel, &mut user) };
    (ok != 0).then(|| (filetime(created), filetime(kernel) + filetime(user)))
}

/// Combine the two Win32 DWORDs into the native 100 ns counter.
fn filetime(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// Read the parent PID from the same process handle that proves the child's creation time.
pub fn process_parent(pid: u32, start: u64) -> Option<u32> {
    // SAFETY: the numeric PID is queried through an owned process handle.
    let handle =
        Handle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) }).ok()?;
    let (created, _) = times(&handle)?;
    if created != start {
        return None;
    }
    u32::try_from(basic(&handle)?.parent).ok()
}

/// Read the actual process parent and the PEB address from the sampled handle.
fn basic(handle: &Handle) -> Option<BasicInformation> {
    // SAFETY: class 0 fills the native PROCESS_BASIC_INFORMATION layout.
    unsafe {
        let mut data: BasicInformation = zeroed();
        let mut written = 0;
        let size = size_of::<BasicInformation>() as u32;
        let status = NtQueryInformationProcess(
            handle.0,
            0,
            (&mut data as *mut BasicInformation).cast(),
            size,
            &mut written,
        );
        (status == 0 && written == size && data.peb != 0).then_some(data)
    }
}
