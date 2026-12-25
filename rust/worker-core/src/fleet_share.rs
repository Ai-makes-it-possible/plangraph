//! The fleet's highest share of a host, `[fleet_share]` of its profile: the one place with these
//! numbers. The slice drop-in is rendered from it and the read-back compares the live cgroup with
//! it. A missing value is no limit.

use crate::fleet_slice::SLICE;
use serde::Deserialize;
use std::{collections::BTreeSet, path::Path};

/// The slice's weight against the user's other work, on every host that states a share.
const FLEET_CPU_WEIGHT: u32 = 50;
/// What the operator does as root when the user manager lacks a controller.
pub const ROOT_STEP: &str = "root step: add /etc/systemd/system/user@.service.d/delegate.conf \
     with `[Service]` and `Delegate=cpu cpuset io memory pids`, run `systemctl daemon-reload` \
     and restart the user manager";

/// The `[fleet_share]` table. Memory is in MiB, as systemd's `M` suffix counts it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "toml::Table")]
pub struct Share {
    /// Percent of all threads of the host.
    pub cpu_percent: Option<u32>,
    pub allowed_cpus: Option<Vec<u32>>,
    pub memory_high_mb: Option<u64>,
    pub memory_max_mb: Option<u64>,
    pub tasks_max: Option<u32>,
}

/// A whole number from 1 to `max`, or the refusal naming the field.
fn number(key: &str, value: &toml::Value, max: u64) -> Result<u64, String> {
    value
        .as_integer()
        .and_then(|n| u64::try_from(n).ok())
        .filter(|n| (1..=max).contains(n))
        .ok_or_else(|| format!("fleet_share.{key} must be a whole number from 1 to {max}"))
}

/// Distinct core numbers, at least one.
fn cores(value: &toml::Value) -> Result<Vec<u32>, String> {
    let refused = || "fleet_share.allowed_cpus must list each core number once".to_owned();
    let list = value
        .as_array()
        .filter(|list| !list.is_empty())
        .ok_or_else(refused)?;
    let mut seen = BTreeSet::new();
    for entry in list {
        let core = entry
            .as_integer()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(refused)?;
        if !seen.insert(core) {
            return Err(refused());
        }
    }
    Ok(seen.into_iter().collect())
}

impl TryFrom<toml::Table> for Share {
    type Error = String;

    /// Check each value by hand, so every refusal names its field.
    fn try_from(table: toml::Table) -> Result<Self, String> {
        let mut share = Self::default();
        const MB: u64 = 1 << 30;
        for (key, value) in &table {
            match key.as_str() {
                "cpu_percent" => share.cpu_percent = Some(number(key, value, 100)? as u32),
                "allowed_cpus" => share.allowed_cpus = Some(cores(value)?),
                "memory_high_mb" => share.memory_high_mb = Some(number(key, value, MB)?),
                "memory_max_mb" => share.memory_max_mb = Some(number(key, value, MB)?),
                "tasks_max" => share.tasks_max = Some(number(key, value, u32::MAX.into())? as u32),
                _ => return Err(format!("fleet_share.{key} is not a field")),
            }
        }
        if let (Some(high), Some(max)) = (share.memory_high_mb, share.memory_max_mb) {
            if high > max {
                return Err("fleet_share.memory_high_mb must not exceed memory_max_mb".into());
            }
        }
        Ok(share)
    }
}

/// One property of the slice, its cgroup file and the controller that enforces it.
struct Property {
    name: &'static str,
    /// The value systemd is given.
    setting: String,
    file: &'static str,
    controller: &'static str,
    /// What the file is compared with.
    expected: Expected,
}

/// The value a cgroup file of the slice must hold.
enum Expected {
    Number(u64),
    /// CPUQuota as percent of one thread, read from `cpu.max`.
    Quota(u64),
    Cores(Vec<u32>),
}

/// The core numbers of a cpuset list such as `0-3,6`.
fn parse_cores(text: &str) -> Option<Vec<u32>> {
    let mut cores = BTreeSet::new();
    for part in text.trim().split(',') {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        cores.extend(first.parse::<u32>().ok()?..=last.parse().ok()?);
    }
    Some(cores.into_iter().collect())
}

impl Expected {
    /// Whether the file's text is this value.
    fn holds(&self, text: &str) -> bool {
        let text = text.trim();
        match self {
            Self::Number(value) => text.parse() == Ok(*value),
            Self::Quota(percent) => text.split_once(' ').is_some_and(|(quota, period)| {
                matches!((quota.parse::<u64>(), period.parse::<u64>()),
                    (Ok(quota), Ok(period)) if quota * 100 == percent * period)
            }),
            Self::Cores(cores) => parse_cores(text).as_ref() == Some(cores),
        }
    }
}

impl Share {
    /// Refuse a core the profile's own trait says the host does not have.
    pub fn check_cores(&self, host_cpus: Option<u32>) -> Result<(), String> {
        match (&self.allowed_cpus, host_cpus) {
            (Some(cores), Some(cpus)) if cores.iter().any(|core| *core >= cpus) => Err(format!(
                "host profile: fleet_share.allowed_cpus names a core beyond traits.cpus = {cpus}"
            )),
            _ => Ok(()),
        }
    }

    /// The properties of the slice on a host with `threads` threads.
    fn properties(&self, threads: u32) -> Vec<Property> {
        let mut list = vec![Property {
            name: "CPUWeight",
            setting: FLEET_CPU_WEIGHT.to_string(),
            file: "cpu.weight",
            controller: "cpu",
            expected: Expected::Number(FLEET_CPU_WEIGHT.into()),
        }];
        if let Some(percent) = self.cpu_percent {
            let quota = u64::from(percent) * u64::from(threads);
            list.push(Property {
                name: "CPUQuota",
                setting: format!("{quota}%"),
                file: "cpu.max",
                controller: "cpu",
                expected: Expected::Quota(quota),
            });
        }
        let memory = [
            ("MemoryHigh", "memory.high", self.memory_high_mb),
            ("MemoryMax", "memory.max", self.memory_max_mb),
        ];
        for (name, file, mb) in memory {
            if let Some(mb) = mb {
                list.push(Property {
                    name,
                    setting: format!("{mb}M"),
                    file,
                    controller: "memory",
                    expected: Expected::Number(mb << 20),
                });
            }
        }
        if let Some(tasks) = self.tasks_max {
            list.push(Property {
                name: "TasksMax",
                setting: tasks.to_string(),
                file: "pids.max",
                controller: "pids",
                expected: Expected::Number(tasks.into()),
            });
        }
        if let Some(cores) = &self.allowed_cpus {
            let setting: Vec<_> = cores.iter().map(u32::to_string).collect();
            list.push(Property {
                name: "AllowedCPUs",
                setting: setting.join(","),
                file: "cpuset.cpus",
                controller: "cpuset",
                expected: Expected::Cores(cores.clone()),
            });
        }
        list
    }

    /// The drop-in of the fleet's slice.
    pub fn slice_dropin(&self, threads: u32) -> String {
        let mut text = String::from("[Slice]\n");
        for property in self.properties(threads) {
            text.push_str(&format!("{}={}\n", property.name, property.setting));
        }
        text
    }

    /// The threads' worth of processor the share allows on a host with `threads` threads.
    pub fn cores(&self, threads: u32) -> f64 {
        let percent = f64::from(self.cpu_percent.unwrap_or(100));
        let quota = f64::from(threads) * percent / 100.0;
        self.allowed_cpus
            .as_ref()
            .map_or(quota, |cores| quota.min(cores.len() as f64))
    }

    /// Why a host with this load cannot take a start of `reservation_mb` within the share.
    pub fn placement_refusal(
        &self,
        reservation_mb: u64,
        load: f64,
        threads: u32,
        max_load_per_core: f64,
    ) -> Option<String> {
        let memory = self.memory_high_mb.or(self.memory_max_mb);
        if let Some(limit) = memory.filter(|limit| reservation_mb > *limit) {
            return Some(format!(
                "fleet share: reservation of {reservation_mb} MB exceeds its memory of {limit} MB"
            ));
        }
        let cores = self.cores(threads);
        (cores < f64::from(threads) && load / cores >= max_load_per_core)
            .then(|| format!("fleet share: load {load:.1} is at or beyond its {cores:.1} cores"))
    }

    /// Where the slice's cgroup differs from the share. `controllers` is what the user manager
    /// was delegated. A slice with no cgroup is named: nothing runs under the share there.
    pub fn read_back(&self, slice: &Path, controllers: &str, threads: u32) -> Vec<String> {
        let delegated: BTreeSet<_> = controllers.split_whitespace().collect();
        let mut findings = Vec::new();
        let properties = self.properties(threads);
        if !slice.is_dir() && properties.iter().any(|p| delegated.contains(p.controller)) {
            findings.push(format!(
                "{SLICE} has no cgroup, so no value of the share can be read back"
            ));
        }
        for property in properties {
            let (name, setting) = (property.name, &property.setting);
            if !delegated.contains(property.controller) {
                findings.push(format!(
                    "{name}={setting} is not enforced: the {} controller is not delegated to the \
                     user manager; {ROOT_STEP}",
                    property.controller
                ));
            } else if slice.is_dir() {
                let live = std::fs::read_to_string(slice.join(property.file));
                if !live
                    .as_ref()
                    .is_ok_and(|text| property.expected.holds(text))
                {
                    let live = live.unwrap_or_else(|_| "unreadable".into());
                    findings.push(format!(
                        "{name} is {} in {}, the profile states {setting}",
                        live.trim(),
                        property.file
                    ));
                }
            }
        }
        findings
    }
}
