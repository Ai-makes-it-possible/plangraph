//! Why a computer is loaded: how fast it creates tasks, which program groups use the CPU and
//! which units restart. Only counters every user may read; of a process only its CPU time,
//! start and the group its short name falls into, never its name or arguments.

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

const CREATIONS: &str = "creations";
const GROUPS: &str = "cpu_groups";
const RESTARTS: &str = "restarts";
/// CPU that no listed process accounts for: mostly work that started and ended between readings.
const UNATTRIBUTED: &str = "unattributed";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Process {
    pub pid: u32,
    /// Start time in ticks since boot: with the pid it names one process.
    pub start: u64,
    /// User and system CPU ticks so far.
    pub ticks: u64,
    pub group: String,
}

/// One reading of the load counters of a computer. A counter that could not be read is None.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Counters {
    pub boot_id: Option<String>,
    pub uptime_s: Option<f64>,
    pub ticks_per_s: u64,
    /// Tasks (processes and threads) created since boot.
    pub created: Option<u64>,
    /// User, nice and system ticks of all processors since boot.
    pub busy_ticks: Option<u64>,
    pub processes: Option<Vec<Process>>,
    /// Automatic restarts per unit since its counter was last cleared.
    pub restarts: Option<BTreeMap<String, u64>>,
    pub restarts_error: Option<String>,
}

/// What happened between two readings. A None measure is unavailable and says why.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Rates {
    pub seconds: Option<f64>,
    pub creations_per_s: Option<f64>,
    /// Processors kept busy by each program group.
    pub cpu_cores: Option<BTreeMap<String, f64>>,
    /// Restarts of each unit that restarted between the readings.
    pub restarts: Option<BTreeMap<String, u64>>,
    pub unavailable: BTreeMap<String, String>,
}

/// The fixed group of a program by its short name; unknown programs share one group.
fn group(name: &str) -> &'static str {
    match name {
        "cargo" | "rustc" | "rustdoc" | "clippy-driver" | "sccache" | "cc" | "cc1" | "cc1plus"
        | "gcc" | "g++" | "clang" | "ld" | "ld.lld" | "lld" | "mold" | "make" | "ninja" => "build",
        "claude" | "codex" | "opencode" | "agy" | "node" => "agent",
        "pytest" => "python",
        "sh" | "bash" | "dash" | "zsh" => "shell",
        "ssh" | "sshd" => "ssh",
        "git" => "git",
        _ if name.starts_with("build-script") => "build",
        _ if name.starts_with("python") => "python",
        _ if name.starts_with("git-") => "git",
        _ if ["systemd", "dbus", "kworker", "ksoftirqd"]
            .iter()
            .any(|prefix| name.starts_with(prefix)) =>
        {
            "system"
        }
        _ => "other",
    }
}

/// One `/proc/<pid>/stat` line; the name may hold spaces and parentheses.
fn process(pid: u32, line: &str) -> Option<Process> {
    let (before, after) = line.rsplit_once(')')?;
    let (_, name) = before.split_once('(')?;
    let fields: Vec<&str> = after.split_whitespace().collect();
    let number = |at: usize| fields.get(at)?.parse::<u64>().ok();
    Some(Process {
        pid,
        start: number(19)?,
        ticks: number(11)?.saturating_add(number(12)?),
        group: group(name).to_owned(),
    })
}

/// Every readable process below `proc_root`; one that ended meanwhile is left out.
fn processes(proc_root: &Path) -> Option<Vec<Process>> {
    let entries = fs::read_dir(proc_root).ok()?;
    Some(
        entries
            .flatten()
            .filter_map(|entry| {
                let pid = entry.file_name().to_str()?.parse().ok()?;
                process(pid, &fs::read_to_string(entry.path().join("stat")).ok()?)
            })
            .collect(),
    )
}

/// Read the counters below `proc_root`. `restarts` is what the service manager answered.
pub fn collect(
    proc_root: &Path,
    ticks_per_s: u64,
    restarts: Result<BTreeMap<String, u64>, String>,
) -> Counters {
    let read = |name: &str| fs::read_to_string(proc_root.join(name)).ok();
    let stat = read("stat").unwrap_or_default();
    let line = |key: &str| stat.lines().find_map(|line| line.strip_prefix(key));
    let busy_ticks = line("cpu ").and_then(|cpu| {
        let mut fields = cpu.split_whitespace().map(|n| n.parse::<u64>().ok());
        Some(
            fields
                .next()??
                .saturating_add(fields.next()??)
                .saturating_add(fields.next()??),
        )
    });
    Counters {
        boot_id: read("sys/kernel/random/boot_id").map(|id| id.trim().to_owned()),
        uptime_s: read("uptime").and_then(|text| text.split_whitespace().next()?.parse().ok()),
        ticks_per_s,
        created: line("processes ").and_then(|n| n.trim().parse().ok()),
        busy_ticks,
        processes: processes(proc_root),
        restarts_error: restarts.as_ref().err().cloned(),
        restarts: restarts.ok(),
    }
}

/// Unit restart counts from `systemctl show --property=Id --property=NRestarts` output,
/// keyed `<scope>/<unit>`.
pub fn parse_restarts(scope: &str, text: &str) -> BTreeMap<String, u64> {
    text.split("\n\n")
        .filter_map(|block| {
            let value = |key: &str| block.lines().find_map(|line| line.strip_prefix(key));
            let count = value("NRestarts=")?.trim().parse().ok()?;
            Some((format!("{scope}/{}", value("Id=")?.trim()), count))
        })
        .collect()
}

/// The longest the service manager may take to answer.
#[cfg(target_os = "linux")]
const SYSTEMCTL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Restart counts of the loaded services of both service managers. An answer of only one of
/// them is not passed off as complete.
#[cfg(target_os = "linux")]
fn unit_restarts() -> Result<BTreeMap<String, u64>, String> {
    let mut counts = BTreeMap::new();
    for (scope, flag) in [("user", Some("--user")), ("system", None)] {
        let mut command = std::process::Command::new("systemctl");
        command
            .args(flag)
            .args(["show", "--property=Id", "--property=NRestarts", "*.service"]);
        let out = crate::host_command::output(&mut command, SYSTEMCTL_TIMEOUT)
            .map_err(|_| format!("{scope} service manager did not answer"))?;
        counts.extend(parse_restarts(scope, &String::from_utf8_lossy(&out)));
    }
    Ok(counts)
}

/// The counters of this computer.
pub fn local() -> Counters {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: sysconf reads a constant of the running kernel.
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        collect(
            Path::new("/proc"),
            u64::try_from(ticks).unwrap_or(0),
            unit_restarts(),
        )
    }
    #[cfg(not(target_os = "linux"))]
    Counters {
        restarts_error: Some("no load counters on this system".into()),
        ..Counters::default()
    }
}

/// Processors each group kept busy between the two process lists.
fn cpu_cores(before: &Counters, now: &Counters, seconds: f64) -> Option<BTreeMap<String, f64>> {
    let tps = now.ticks_per_s as f64;
    if tps <= 0.0 {
        return None;
    }
    let earlier: BTreeMap<(u32, u64), u64> = before
        .processes
        .as_ref()?
        .iter()
        .map(|p| ((p.pid, p.start), p.ticks))
        .collect();
    let started_after = before.uptime_s? * tps;
    let mut ticks: BTreeMap<String, u64> = BTreeMap::new();
    for process in now.processes.as_ref()? {
        let used = match earlier.get(&(process.pid, process.start)) {
            Some(then) => process.ticks.saturating_sub(*then),
            // New since the earlier reading: all of its time fell into this interval.
            None if process.start as f64 >= started_after => process.ticks,
            None => 0,
        };
        if used > 0 {
            *ticks.entry(process.group.clone()).or_default() += used;
        }
    }
    let listed: u64 = ticks.values().sum();
    if let Some((all, then)) = now.busy_ticks.zip(before.busy_ticks) {
        if all >= then {
            ticks.insert(UNATTRIBUTED.to_owned(), (all - then).saturating_sub(listed));
        }
    }
    Some(
        ticks
            .into_iter()
            .map(|(group, ticks)| (group, ticks as f64 / tps / seconds))
            .collect(),
    )
}

/// The rates between two readings. A reboot, a counter that went back or a missing reading
/// makes a measure unavailable; it is never a spike and never a zero.
pub fn rates(before: Option<&Counters>, now: &Counters) -> Rates {
    let mut rates = Rates::default();
    let seconds = |before: &Counters| {
        if before.boot_id != now.boot_id {
            return Err("reboot");
        }
        match before.uptime_s.zip(now.uptime_s) {
            Some((then, at)) if at > then => Ok(at - then),
            Some(_) => Err("clock reset"),
            None => Err("no uptime"),
        }
    };
    let interval = before
        .ok_or("no earlier reading")
        .and_then(|before| Ok((before, seconds(before)?)));
    let (before, seconds) = match interval {
        Ok(interval) => interval,
        Err(why) => {
            for measure in [CREATIONS, GROUPS, RESTARTS] {
                rates.unavailable.insert(measure.into(), why.into());
            }
            return rates;
        }
    };
    rates.seconds = Some(seconds);
    let mut missing = |measure: &str, why: &str| {
        rates.unavailable.insert(measure.into(), why.into());
    };
    match before.created.zip(now.created) {
        Some((then, at)) if at >= then => {
            rates.creations_per_s = Some((at - then) as f64 / seconds);
        }
        Some(_) => missing(CREATIONS, "counter reset"),
        None => missing(CREATIONS, "task counter not readable"),
    }
    rates.cpu_cores = cpu_cores(before, now, seconds);
    if rates.cpu_cores.is_none() {
        rates
            .unavailable
            .insert(GROUPS.into(), "process times not readable".into());
    }
    match before.restarts.as_ref().zip(now.restarts.as_ref()) {
        Some((then, at)) => {
            // A unit whose counter went back was cleared or reloaded: no restart is claimed.
            let restarted = at.iter().filter_map(|(unit, count)| {
                let delta = count.checked_sub(*then.get(unit)?)?;
                (delta > 0).then(|| (unit.clone(), delta))
            });
            rates.restarts = Some(restarted.collect());
        }
        None => {
            let why = now
                .restarts_error
                .as_ref()
                .or(before.restarts_error.as_ref());
            let why = why.map_or("restart counts not readable", String::as_str);
            rates.unavailable.insert(RESTARTS.into(), why.into());
        }
    }
    rates
}
