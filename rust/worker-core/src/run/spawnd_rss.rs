//! RSS and instance evidence shared by the serving daemon and local oversight.
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const DEFAULT_CAP_BYTES: u64 = 1_000_000_000;
pub const SAMPLE_FILE: &str = "spawnd-rss.json";
pub const RESTART_FILE: &str = "spawnd-rss-restart.json";
pub const SAMPLE_MAX_AGE_SECS: u64 = 90;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Instance {
    pub pid: u32,
    pub start_ticks: u64,
    pub boot_id: String,
}

impl Instance {
    /// Identify a Linux process across PID reuse and reboot.
    pub fn read(proc_root: &Path, pid: u32) -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            let boot_id =
                std::fs::read_to_string(proc_root.join("sys/kernel/random/boot_id")).ok()?;
            let boot_id = boot_id.trim();
            if boot_id.is_empty() {
                return None;
            }
            Some(Self {
                pid,
                start_ticks: crate::run::group_unix::proc_start_time(proc_root, pid)?,
                boot_id: boot_id.to_owned(),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (proc_root, pid);
            None
        }
    }

    /// Sample RSS from this instance only, even if the PID disappears during the read.
    pub fn rss_bytes(&self, proc_root: &Path) -> Option<u64> {
        let status =
            std::fs::read_to_string(proc_root.join(self.pid.to_string()).join("status")).ok()?;
        let mut fields = status
            .lines()
            .find_map(|line| line.strip_prefix("VmRSS:"))?
            .split_whitespace();
        let value = fields.next()?.parse::<u64>().ok()?;
        (fields.next() == Some("kB") && Self::read(proc_root, self.pid).as_ref() == Some(self))
            .then(|| value.checked_mul(1024))
            .flatten()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Sample {
    pub instance: Option<Instance>,
    pub source: Option<String>,
    pub rss_bytes: Option<u64>,
    pub cap_bytes: u64,
    pub restart_enabled: bool,
    pub observed_at: u64,
    pub serve_elapsed_seconds: u64,
    pub action: String,
}

impl Sample {
    /// Only a value strictly above the configured threshold triggers an alarm.
    pub fn over_cap(&self) -> bool {
        self.rss_bytes.is_some_and(|rss| rss > self.cap_bytes)
    }

    /// Treat old, replaced and unbound samples as unavailable.
    pub fn current(&self, proc_root: &Path, now: u64) -> bool {
        now.checked_sub(self.observed_at)
            .is_some_and(|age| age <= SAMPLE_MAX_AGE_SECS)
            && self.instance.as_ref().is_some_and(|instance| {
                Instance::read(proc_root, instance.pid).as_ref() == Some(instance)
            })
    }
}
