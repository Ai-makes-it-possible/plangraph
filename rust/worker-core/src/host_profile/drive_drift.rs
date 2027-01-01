//! Profile findings for missing mounts and drive free-space floors.
use super::{Drive, HostProfile};
use serde::Deserialize;

/// A WSL mount's Windows backing file and the logon task that attaches it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WslDisk {
    pub vhdx: String,
    pub task: String,
}

impl WslDisk {
    /// Check the Linux mount path, absolute Windows backing file, and scheduled task.
    pub(super) fn validate(&self, path: &str) -> Result<(), String> {
        let windows_path = self.vhdx.as_bytes();
        if !path.starts_with('/')
            || !windows_path.first().is_some_and(u8::is_ascii_alphabetic)
            || windows_path.get(1..3) != Some(b":\\")
            || !self.vhdx.to_ascii_lowercase().ends_with(".vhdx")
            || self.task.trim().is_empty()
            || self
                .vhdx
                .chars()
                .chain(self.task.chars())
                .any(char::is_control)
        {
            return Err(format!("host profile: invalid WSL disk for {path}"));
        }
        Ok(())
    }
}

/// Where a profile and its configured state disagree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drift {
    Missing(String),
    WslUnmounted {
        path: String,
        task: String,
    },
    BelowMinFree {
        path: String,
        free_gb: u64,
        min_gb: u64,
    },
}

impl std::fmt::Display for Drift {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(path) => write!(f, "drive missing: {path}"),
            Self::WslUnmounted { path, task } => {
                write!(f, "WSL drive unmounted: {path} (logon task {task})")
            }
            Self::BelowMinFree {
                path,
                free_gb,
                min_gb,
            } => {
                write!(
                    f,
                    "drive below min_free_gb: {path}: free {free_gb} GB, need {min_gb} GB"
                )
            }
        }
    }
}

impl HostProfile {
    /// Every configured drive that is missing or below its `min_free_gb`, in drive order.
    pub fn drift(&self, free_gb: &dyn Fn(&Drive) -> Option<u64>) -> Vec<Drift> {
        let mut drives: Vec<&Drive> = self.drives.iter().collect();
        drives.sort_by_key(|d| d.order);
        drives
            .into_iter()
            .filter(|d| d.exclude.is_none())
            .filter_map(|d| match free_gb(d) {
                None => Some(d.wsl.as_ref().map_or_else(
                    || Drift::Missing(d.path.clone()),
                    |wsl| Drift::WslUnmounted {
                        path: d.path.clone(),
                        task: wsl.task.clone(),
                    },
                )),
                Some(free) if free < d.min_free_gb => Some(Drift::BelowMinFree {
                    path: d.path.clone(),
                    free_gb: free,
                    min_gb: d.min_free_gb,
                }),
                Some(_) => None,
            })
            .collect()
    }
}

impl Drive {
    /// Check ordered limits and ensure their GiB values convert to bytes.
    pub(super) fn validate_hygiene_limits(&self) -> Result<(), String> {
        if self
            .alarm_free_gb
            .into_iter()
            .chain(self.cleanup_free_gb)
            .any(|value| value > (u64::MAX >> 30))
        {
            return Err(format!(
                "host profile: hygiene free-space limit of {} cannot fit in bytes",
                self.path
            ));
        }
        if self
            .alarm_free_gb
            .zip(self.cleanup_free_gb)
            .is_some_and(|(alarm, cleanup)| cleanup <= alarm)
        {
            return Err(format!(
                "host profile: cleanup_free_gb of {} must exceed alarm_free_gb",
                self.path
            ));
        }
        Ok(())
    }
}
