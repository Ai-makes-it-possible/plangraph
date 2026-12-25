//! The fleet's systemd user slice: what lands in it, at which weight, and whether it is full.
//! `agent.slice` holds `agent-runs.slice` and `agent-tests.slice`, so its limits cover both.

use crate::{
    priority,
    run::{group::RunLimits, record::RunRecord},
};
use serde_json::Value;
use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
};

/// The slice that carries the host's share.
pub const SLICE: &str = "agent.slice";
/// Where builds and tests started from a shell go.
pub const TESTS_SLICE: &str = "agent-tests.slice";
/// The run card and run record field that names a priority class.
const CLASS_FIELD: &str = "priority_class";

/// The `CPUWeight` of a run of this class. No class, and an unknown one, is the lowest.
pub fn class_weight(class: Option<&str>) -> u32 {
    match class {
        Some("high") => 400,
        Some("normal") => 200,
        _ => 100,
    }
}

/// Keep the card's class in the run record.
pub fn record_class(card: &Value, record: &mut Value) {
    if let Some(class) = card[CLASS_FIELD].as_str() {
        record[CLASS_FIELD] = class.into();
    }
}

/// The supervisor's limits with the class this run's record names.
pub fn limits_for(limits: &RunLimits, record: &RunRecord) -> RunLimits {
    let mut limits = limits.clone();
    limits.priority_class = record
        .get(CLASS_FIELD)
        .and_then(Value::as_str)
        .map(str::to_owned);
    limits
}

/// The drop-in that host sync renders the share into.
pub fn drop_in(home: &Path) -> PathBuf {
    crate::host_projection::config_dir(home)
        .with_file_name("systemd")
        .join(format!("user/{SLICE}.d/90-plangraph-host-profile.conf"))
}

/// The cgroup of this user's manager, whose controllers say what it may set.
#[cfg(unix)]
pub fn manager_cgroup() -> PathBuf {
    // SAFETY: getuid cannot fail and takes nothing.
    let uid = unsafe { libc::getuid() };
    PathBuf::from(format!(
        "/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service"
    ))
}

/// The threads of this host, whatever cores the calling process is allowed.
pub fn host_threads() -> u32 {
    #[cfg(unix)]
    // SAFETY: sysconf takes a plain integer.
    let online = u32::try_from(unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }).ok();
    #[cfg(not(unix))]
    let online = std::thread::available_parallelism()
        .ok()
        .and_then(|count| u32::try_from(count.get()).ok());
    online.filter(|count| *count > 0).unwrap_or(1)
}

/// A numeric cgroup file; `max` and an absent file are no number.
fn read_number(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// Why the slice with these cgroup files cannot take another start of `reservation_mb`.
/// Reclaimable file cache does not count as used memory.
pub fn start_refusal(slice: &Path, reservation_mb: u64) -> Option<String> {
    let number = |name: &str| read_number(&slice.join(name));
    if let (Some(tasks), Some(limit)) = (number("pids.current"), number("pids.max")) {
        if tasks >= limit {
            return Some(format!(
                "fleet share: {tasks} processes run, the limit is {limit} processes"
            ));
        }
    }
    let limit = number("memory.high").or_else(|| number("memory.max"))?;
    let stat = std::fs::read_to_string(slice.join("memory.stat")).unwrap_or_default();
    let cache: u64 = stat
        .lines()
        .find_map(|line| line.strip_prefix("inactive_file ")?.parse().ok())
        .unwrap_or(0);
    let used = number("memory.current")?.saturating_sub(cache) >> 20;
    let limit = limit >> 20;
    (used + reservation_mb > limit).then(|| {
        format!(
            "fleet share: {used} MB in use and {reservation_mb} MB reserved exceed its \
             {limit} MB of memory"
        )
    })
}

/// Ask the user manager to move `pid` into a scope of its own under the tests slice.
/// `systemd-run` cannot adopt a running process, so the manager is called directly.
fn join_command(pid: u32) -> Command {
    let mut command = Command::new("busctl");
    command
        .args(["--user", "--quiet", "call", "org.freedesktop.systemd1"])
        .args([
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
        ])
        .args(["StartTransientUnit", "ssa(sv)a(sa(sv))"])
        .arg(format!("plangraph-build-{pid}.scope"))
        .args(["fail", "3", "PIDs", "au", "1"])
        .arg(pid.to_string())
        .args(["Slice", "s", TESTS_SLICE])
        .args(["CollectMode", "s", "inactive-or-failed", "0"]);
    command
}

/// Move `pid` when the host states a share and its `cgroup` is not under the fleet's slice.
/// `true` when the manager was asked.
pub fn join_with(
    drop_in: &Path,
    cgroup: &Path,
    pid: u32,
    run: impl FnOnce(Command) -> io::Result<()>,
) -> io::Result<bool> {
    if !drop_in.is_file() || cgroup.components().any(|part| part.as_os_str() == SLICE) {
        return Ok(false);
    }
    run(join_command(pid)).map(|()| true)
}

/// Run this process, and what it starts, in the class and on a host with a share in the slice.
/// A manager that refuses is reported and the work goes on.
pub fn enter(class: priority::Class) {
    priority::enter(class);
    #[cfg(target_os = "linux")]
    if let Some(home) = std::env::var_os("HOME") {
        let text = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
        let cgroup = crate::run::group_unix::cgroup_path(&text).unwrap_or(Path::new(""));
        let joined = join_with(
            &drop_in(Path::new(&home)),
            cgroup,
            std::process::id(),
            |mut command| {
                crate::host_command::output(&mut command, std::time::Duration::from_secs(10))
                    .map(drop)
            },
        );
        if let Err(error) = joined {
            eprintln!("fleet share: this process stays outside {SLICE}: {error}");
        }
    }
}
