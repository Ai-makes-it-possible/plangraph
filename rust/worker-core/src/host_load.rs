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
    /// Rows are missing from `processes`: one could not be read, or other users' are hidden.
    #[serde(default)]
    pub processes_partial: bool,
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
    /// Why `cpu_cores` does not cover all CPU use; absent when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_partial: Option<String>,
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

/// Whether a read failed because the process ended meanwhile (`ESRCH` is 3).
fn ended(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(3)
}

/// Every readable process below `proc_root`, and whether rows are missing. One that ended
/// meanwhile is not missing. A restricted `/proc` lists other users' processes as unreadable
/// or not at all; process 1 is such a process.
fn processes(proc_root: &Path) -> Option<(Vec<Process>, bool)> {
    let entries = fs::read_dir(proc_root).ok()?;
    let mut partial = fs::read(proc_root.join("1/stat")).is_err();
    let mut rows = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            partial = true;
            continue;
        };
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        // A program name need not be UTF-8.
        match fs::read(entry.path().join("stat")) {
            Ok(line) => match process(pid, &String::from_utf8_lossy(&line)) {
                Some(row) => rows.push(row),
                None => partial = true,
            },
            Err(error) if ended(&error) => {}
            Err(_) => partial = true,
        }
    }
    Some((rows, partial))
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
    let (processes, processes_partial) = processes(proc_root).unzip();
    Counters {
        boot_id: read("sys/kernel/random/boot_id").map(|id| id.trim().to_owned()),
        uptime_s: read("uptime").and_then(|text| text.split_whitespace().next()?.parse().ok()),
        ticks_per_s,
        created: line("processes ").and_then(|n| n.trim().parse().ok()),
        busy_ticks,
        processes,
        processes_partial: processes_partial.unwrap_or_default(),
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

/// The longest one service manager may take to answer: both together stay inside the time the
/// caller of `pg-spawnd host-load` allows.
#[cfg(target_os = "linux")]
const SYSTEMCTL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// `host-load.toml`: the units this computer reports restarts for.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnitFile {
    version: u32,
    #[serde(default)]
    systemd_user_units: Vec<String>,
    #[serde(default)]
    systemd_system_units: Vec<String>,
    #[serde(default)]
    windows_services: Vec<String>,
    windows_process_channel: Option<String>,
}

/// The user and system units of a `host-load.toml` text. Only exact names count: a pattern, a
/// repeated name or an unknown key makes the file invalid.
pub fn configured_units(text: &str) -> Result<[Vec<String>; 2], String> {
    let invalid = || "host-load.toml is invalid".to_owned();
    let file: UnitFile = toml::from_str(text).map_err(|_| invalid())?;
    let exact = |names: &[String]| {
        let distinct: std::collections::BTreeSet<&String> = names.iter().collect();
        distinct.len() == names.len()
            && names.iter().all(|name| {
                !name.is_empty() && !name.starts_with('-') && !name.contains(['*', '?', '['])
            })
    };
    let lists = [
        &file.systemd_user_units,
        &file.systemd_system_units,
        &file.windows_services,
    ];
    let channel = file.windows_process_channel.as_deref().unwrap_or("off");
    if file.version != 1
        || !lists.into_iter().all(|names| exact(names))
        || !["off", "security", "sysmon"].contains(&channel)
    {
        return Err(invalid());
    }
    Ok([file.systemd_user_units, file.systemd_system_units])
}

/// The units configured for this computer; without the file there are none.
#[cfg(target_os = "linux")]
fn local_units() -> Result<[Vec<String>; 2], String> {
    let home = std::env::home_dir().unwrap_or_default();
    let path = crate::host_projection::config_dir(&home).join("host-load.toml");
    match fs::read_to_string(path) {
        Ok(text) => configured_units(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(_) => Err("host-load.toml is unreadable".into()),
    }
}

/// Restart counts of the configured units, and why a service manager that was asked gave none.
#[cfg(target_os = "linux")]
fn unit_restarts(units: &[Vec<String>; 2]) -> (BTreeMap<String, u64>, Option<String>) {
    let (mut counts, mut failed) = (BTreeMap::new(), None);
    for ((scope, flag), names) in [("user", Some("--user")), ("system", None)]
        .into_iter()
        .zip(units)
    {
        if names.is_empty() {
            continue;
        }
        let mut command = std::process::Command::new("systemctl");
        command
            .args(flag)
            .args(["show", "--property=Id", "--property=NRestarts", "--"])
            .args(names);
        match crate::host_command::output(&mut command, SYSTEMCTL_TIMEOUT) {
            Ok(out) => counts.extend(parse_restarts(scope, &String::from_utf8_lossy(&out))),
            Err(_) => failed = Some(format!("{scope} service manager did not answer")),
        }
    }
    (counts, failed)
}

/// The counters of this computer.
pub fn local() -> Counters {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: sysconf reads a constant of the running kernel.
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        let (restarts, partial) = match local_units() {
            Ok(units) => match unit_restarts(&units) {
                (counts, Some(why)) if counts.is_empty() => (Err(why), None),
                (counts, failed) => (Ok(counts), failed),
            },
            Err(why) => (Err(why), None),
        };
        let mut counters = collect(
            Path::new("/proc"),
            u64::try_from(ticks).unwrap_or(0),
            restarts,
        );
        counters.restarts_error = counters.restarts_error.or(partial);
        counters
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
            let sum = ticks.entry(process.group.clone()).or_default();
            *sum = sum.saturating_add(used);
        }
    }
    let listed = ticks
        .values()
        .fold(0u64, |sum, used| sum.saturating_add(*used));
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
    } else {
        let total = before.busy_ticks.zip(now.busy_ticks);
        rates.cpu_partial = if before.processes_partial || now.processes_partial {
            Some("some process rows could not be read".into())
        } else if total.is_none_or(|(then, at)| at < then) {
            Some("total CPU counter not readable".into())
        } else {
            None
        };
    }
    match before.restarts.as_ref().zip(now.restarts.as_ref()) {
        Some((then, at)) => {
            // A unit whose counter went back was cleared or reloaded: no restart is claimed.
            let restarted = at.iter().filter_map(|(unit, count)| {
                let delta = count.checked_sub(*then.get(unit)?)?;
                (delta > 0).then(|| (unit.clone(), delta))
            });
            rates.restarts = Some(restarted.collect());
            // One service manager of the two did not answer: what the other said stands.
            if let Some(why) = now
                .restarts_error
                .as_ref()
                .or(before.restarts_error.as_ref())
            {
                rates.unavailable.insert(RESTARTS.into(), why.clone());
            }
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
