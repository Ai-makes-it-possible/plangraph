//! Owner-side scope authority outside the writer's writable run directory.
use pg_spawnd::lane_keeper::LiveGrant;
use pg_worker_core::run::{
    record::valid_run_id,
    record_file::{read_json, ReadError},
    record_io::atomic_write_private,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Binding {
    pub principal: Option<String>,
    pub parent: Option<String>,
    #[serde(default)]
    pub grants: BTreeMap<String, LiveGrant>,
}

fn path(state: &Path, run: &str) -> Result<PathBuf, String> {
    valid_run_id(run)
        .then(|| state.join("run-lifecycle/scope").join(run))
        .ok_or("invalid scope run id".into())
}

impl Binding {
    pub fn load(state: &Path, run: &str) -> Result<Option<Self>, String> {
        match read_json(&path(state, run)?) {
            Ok(row) => serde_json::from_value(row)
                .map(Some)
                .map_err(|e| e.to_string()),
            Err(ReadError::Missing) => Ok(None),
            Err(ReadError::Invalid) => Err("invalid supervisor scope binding".into()),
        }
    }

    pub fn save(&self, state: &Path, run: &str) -> Result<(), String> {
        atomic_write_private(
            &path(state, run)?,
            &serde_json::to_vec(self).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())
    }
}

/// Pin launch attribution before the child has access to its writable run files.
pub(crate) fn bind(state: &Path, record: &Value) -> Result<(), String> {
    let run = record["run_id"].as_str().ok_or("scope run id missing")?;
    Binding {
        principal: record["keeper_parent_principal"]
            .as_str()
            .map(str::to_owned),
        #[cfg(target_os = "linux")]
        parent: parent(state),
        ..Binding::default()
    }
    .save(state, run)
}

#[cfg(target_os = "linux")]
fn supervisor(state: &Path, pid: u32) -> Option<PathBuf> {
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), pid)?;
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let marker = format!("pid-{pid}-{start}-{}", boot.trim());
    Some(state.join("run-lifecycle/scope").join(marker))
}

#[cfg(target_os = "linux")]
fn parent(state: &Path) -> Option<String> {
    std::iter::successors(Some(std::process::id()), |pid| {
        pg_worker_core::run::group_unix::proc_parent(Path::new("/proc"), *pid)
    })
    .skip(1)
    .take(64)
    .find_map(|pid| {
        read_json(&supervisor(state, pid)?)
            .ok()?
            .as_str()
            .map(str::to_owned)
    })
}

/// Record the running supervisor in the owner state used to find the nearest ancestor.
#[cfg(target_os = "linux")]
pub(crate) fn activate(state: &Path, record_path: &Path) -> Result<(), String> {
    let path = supervisor(state, std::process::id()).ok_or("scope supervisor unavailable")?;
    let dir = record_path.parent().ok_or("scope run directory missing")?;
    let run = dir.file_name().and_then(|name| name.to_str());
    atomic_write_private(&path, serde_json::json!(run).to_string().as_bytes())
        .map_err(|e| e.to_string())
}
