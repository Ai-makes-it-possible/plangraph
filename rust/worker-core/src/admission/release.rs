//! The installed launch contract and the evidence each host supplies about its release.
use crate::{
    host_command,
    run::record_file::{open_record, read_json, ReadError, MAX_RECORD_BYTES},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read},
    path::Path,
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

// Bound both the checkout and the installed release to the recent B5 compatibility window.
pub(super) const MAX_COMMITS_BEHIND_MAIN: u64 = 16;
const MAX_BEHIND_INSTALL_AGE: u64 = 24 * 60 * 60;
const ACTIVATION_FAILURE: &str = "placement-release-activation-failed.json";
const DIRECT_ACTIVATION: &str = "placement-release-activation-pending";

/// Versions a caller needs from the executable that will handle the run.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct ReleaseContract {
    pub launch_protocol: u32,
    pub run_record_schema: u32,
    pub placement_record_schema: u32,
}

impl Default for ReleaseContract {
    /// The native steps launch protocol and the current run and placement record formats.
    fn default() -> Self {
        Self {
            launch_protocol: 1,
            run_record_schema: 1,
            placement_record_schema: 1,
        }
    }
}

/// State of the host's most recent activation.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Activation {
    Active,
    Failed,
    Partial,
    #[serde(other)]
    Unknown,
}

/// Installed release evidence reported by the responding host.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ReleaseEvidence {
    #[serde(flatten)]
    pub contract: ReleaseContract,
    pub activation: Activation,
    pub installed_at: Option<u64>,
    pub behind_main: Option<u64>,
}

impl ReleaseEvidence {
    /// Compare versions and check the age of a release while main has newer commits.
    pub(super) fn require(&self, wanted: ReleaseContract, now: u64) -> Result<(), String> {
        for (name, actual, expected) in [
            (
                "launch protocol",
                self.contract.launch_protocol,
                wanted.launch_protocol,
            ),
            (
                "run record schema",
                self.contract.run_record_schema,
                wanted.run_record_schema,
            ),
            (
                "placement record schema",
                self.contract.placement_record_schema,
                wanted.placement_record_schema,
            ),
        ] {
            if actual != expected {
                return Err(format!(
                    "{name} mismatch: host has {actual}, caller needs {expected}"
                ));
            }
        }
        match self.activation {
            Activation::Active => {}
            Activation::Failed => return Err("failed activation of the installed release".into()),
            Activation::Partial => return Err("half activation of the installed release".into()),
            Activation::Unknown => return Err("unknown: release activation receipt".into()),
        }
        if self.behind_main != Some(0) {
            let age = self
                .installed_at
                .and_then(|installed| now.checked_sub(installed))
                .ok_or("unknown: release install time")?;
            if age > MAX_BEHIND_INSTALL_AGE {
                let lag = if self.behind_main.is_some() {
                    "main moved"
                } else {
                    "installed lag is unknown"
                };
                return Err(format!(
                    "release install older than 24 hours ({age} s) while {lag}"
                ));
            }
        }
        Ok(())
    }
}

/// Keep an interrupted binary-only activation visible to placement.
pub fn begin_direct_activation(state: &Path) -> io::Result<()> {
    crate::run::record_io::atomic_write_private(&state.join(DIRECT_ACTIVATION), b"pending\n")
}

/// Retire the pending marker after the release receipt or a failure is durable.
pub fn finish_direct_activation(state: &Path, success: bool) -> io::Result<()> {
    if success {
        if let Err(error) = std::fs::remove_file(state.join(ACTIVATION_FAILURE)) {
            if error.kind() != io::ErrorKind::NotFound {
                return Err(error);
            }
        }
    } else {
        record_failed_activation(state)?;
    }
    match std::fs::remove_file(state.join(DIRECT_ACTIVATION)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Publish a failed install before rollback can remove the interrupted-activation journal.
pub fn record_failed_activation(state: &Path) -> io::Result<()> {
    let failed_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    let row = serde_json::json!({"failed_at_ms": failed_at_ms});
    crate::run::record_io::atomic_write_private(
        &state.join(ACTIVATION_FAILURE),
        &serde_json::to_vec(&row)?,
    )
}

/// Observe the last release receipt and local origin/main without fetching or changing the host.
pub fn observe(state: &Path, repo: &Path) -> ReleaseEvidence {
    let receipt = ["release-built-tree.json", "release-keeper-built-tree.json"]
        .into_iter()
        .filter_map(|name| installed(&state.join(name)))
        .max_by_key(|(_, modified)| *modified);
    let modified = receipt.as_ref().map(|(_, time)| *time);
    let activation = match read_json(&state.join(ACTIVATION_FAILURE)) {
        Ok(row) => match row["failed_at_ms"].as_u64() {
            Some(failed) if modified.is_none_or(|time| failed >= time) => Activation::Failed,
            Some(_) => activation_state(state, modified),
            None => Activation::Unknown,
        },
        Err(ReadError::Missing) => activation_state(state, modified),
        Err(ReadError::Invalid) => Activation::Unknown,
    };
    ReleaseEvidence {
        contract: ReleaseContract::default(),
        activation,
        installed_at: modified.map(|ms| ms / 1000),
        behind_main: receipt.and_then(|(head, _)| commits_behind(repo, &head)),
    }
}

/// An activation journal remains visible until an install has been completed or rolled back.
fn activation_state(state: &Path, installed: Option<u64>) -> Activation {
    match state.join(DIRECT_ACTIVATION).symlink_metadata() {
        Ok(_) => return Activation::Partial,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Activation::Unknown,
    }
    match state.join("rollout-restore.json").symlink_metadata() {
        Ok(_) => Activation::Partial,
        Err(error) if error.kind() == io::ErrorKind::NotFound && installed.is_some() => {
            Activation::Active
        }
        Err(_) => Activation::Unknown,
    }
}

/// Read installation time and identity from the same bounded, regular receipt.
fn installed(path: &Path) -> Option<(String, u64)> {
    let file = open_record(path).ok()?;
    let metadata = file.metadata().ok()?;
    if metadata.len() > MAX_RECORD_BYTES {
        return None;
    }
    let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return None;
    }
    let row: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let head = row["activated_head"]
        .as_str()
        .or(row["build_head"].as_str())?;
    if !matches!(row["schema"].as_u64(), Some(1 | 2))
        || !matches!(head.len(), 40 | 64)
        || !head.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !row["binaries"][format!("pg-spawnd{}", std::env::consts::EXE_SUFFIX)].is_object()
    {
        return None;
    }
    Some((head.to_owned(), modified.as_millis().try_into().ok()?))
}

/// Count commits origin/main has that the installed revision lacks.
fn commits_behind(repo: &Path, head: &str) -> Option<u64> {
    let mut command = Command::new("git");
    host_command::isolate_git(&mut command);
    let bytes = host_command::output(
        command.current_dir(repo).args([
            "rev-list",
            "--count",
            &format!("{head}..refs/remotes/origin/main"),
            "--",
        ]),
        Duration::from_millis(350),
    )
    .ok()?;
    std::str::from_utf8(&bytes).ok()?.trim().parse().ok()
}

/// Find the release evidence beside host-sync state for the registered local checkout.
pub fn for_local_host(host: &crate::hosts::HostEntry) -> Option<ReleaseEvidence> {
    let repo = host.repo("plangraph")?;
    let home = std::env::home_dir()?;
    Some(observe(&state_path(&home), Path::new(&repo.root)))
}

/// Match the installed release's state path independently of the spawner run directory.
pub fn state_path(home: &Path) -> std::path::PathBuf {
    crate::fleet_collect::state_path(home, |key| {
        (key == "XDG_STATE_HOME")
            .then(|| std::env::var_os(key))
            .flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Exercise the installed receipt, real tracking ref and rollback evidence together.
    #[test]
    fn probe_reports_installed_lag_and_activation_health() {
        let root = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = crate::git_test_support::command(root.path())
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q"]);
        git(&["commit", "-qm", "installed", "--allow-empty"]);
        let installed_head = git(&["rev-parse", "HEAD"]);
        for _ in 0..16 {
            git(&["commit", "-qm", "main advance", "--allow-empty"]);
        }
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let state = root.path().join("state");
        std::fs::create_dir(&state).unwrap();
        let stamp = state.join("release-built-tree.json");
        let name = format!("pg-spawnd{}", std::env::consts::EXE_SUFFIX);
        std::fs::write(
            &stamp,
            json!({
                "schema":2,"build_head":installed_head,"binaries":{(name):{}}
            })
            .to_string(),
        )
        .unwrap();
        let sample = || observe(&state, root.path());
        assert_eq!(sample().behind_main, Some(16));
        assert_eq!(sample().activation, Activation::Active);
        let pending = state.join("placement-release-activation-pending");
        std::fs::write(&pending, "").unwrap();
        assert_eq!(sample().activation, Activation::Partial);
        std::fs::remove_file(pending).unwrap();
        let journal = state.join("rollout-restore.json");
        std::fs::write(&journal, "{}").unwrap();
        assert_eq!(sample().activation, Activation::Partial);
        record_failed_activation(&state).unwrap();
        std::fs::remove_file(journal).unwrap();
        assert_eq!(sample().activation, Activation::Failed);
        std::fs::File::open(stamp)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(1))
            .unwrap();
        assert_eq!(sample().activation, Activation::Active);
    }
}
