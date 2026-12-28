//! Process references and per-tree protection.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::PathBuf,
};

/// Versioned process paths. Byte arrays preserve paths that are not UTF-8.
#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HygieneInventory {
    version: u8,
    pub(crate) cwds: BTreeSet<Vec<u8>>,
    pub(crate) open_paths: BTreeSet<Vec<u8>>,
    pub(crate) cargo_targets: BTreeSet<Vec<u8>>,
    /// Whether a readable process name identified a live build.
    #[serde(default)]
    pub(crate) building: bool,
    /// Process IDs and names that the observable inventory could only partially inspect.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unreadable_processes: BTreeMap<String, String>,
    /// Unreadable PIDs whose effective user is known to differ from the cleanup user's.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) foreign_unreadable_processes: BTreeSet<String>,
    /// Own unreadable PIDs verified as session helpers or covered by visible paths.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) scoped_unreadable_processes: BTreeSet<String>,
    /// Unreadable processes that prevent certifying the cleanup account's activity.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) blocking_processes: BTreeSet<String>,
    /// A reader that omits this field cannot certify all processes of the cleanup user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) own_processes_complete: Option<bool>,
}

fn paths(bytes: &BTreeSet<Vec<u8>>) -> impl Iterator<Item = &Path> {
    bytes
        .iter()
        .map(|bytes| Path::new(OsStr::from_bytes(bytes)))
}

impl Default for HygieneInventory {
    fn default() -> Self {
        Self {
            version: 1,
            cwds: BTreeSet::new(),
            open_paths: BTreeSet::new(),
            cargo_targets: BTreeSet::new(),
            building: false,
            unreadable_processes: BTreeMap::new(),
            foreign_unreadable_processes: BTreeSet::new(),
            scoped_unreadable_processes: BTreeSet::new(),
            blocking_processes: BTreeSet::new(),
            own_processes_complete: Some(true),
        }
    }
}

impl HygieneInventory {
    /// Fold one process's evidence into the whole inventory.
    pub(crate) fn merge(&mut self, mut row: Self) {
        self.cwds.append(&mut row.cwds);
        self.open_paths.append(&mut row.open_paths);
        self.cargo_targets.append(&mut row.cargo_targets);
        self.building |= row.building;
        self.own_processes_complete = self
            .own_processes_complete
            .zip(row.own_processes_complete)
            .map(|(complete, next)| complete && next);
        self.unreadable_processes
            .append(&mut row.unreadable_processes);
        self.foreign_unreadable_processes
            .append(&mut row.foreign_unreadable_processes);
        self.scoped_unreadable_processes
            .append(&mut row.scoped_unreadable_processes);
        self.blocking_processes.append(&mut row.blocking_processes);
    }

    /// Decode and validate the path inventory returned by a process reader.
    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        let rows: Self = serde_json::from_slice(bytes).map_err(|_| invalid_inventory())?;
        if rows.version != 1
            || rows.references().any(|path| {
                !path.is_absolute()
                    || path.as_os_str().as_bytes().contains(&0)
                    || path
                        .components()
                        .any(|part| part == std::path::Component::ParentDir)
            })
        {
            return Err(invalid_inventory());
        }
        Ok(rows)
    }

    /// Iterate over all known paths held by live processes.
    pub(crate) fn references(&self) -> impl Iterator<Item = &Path> {
        paths(&self.cwds)
            .chain(paths(&self.open_paths))
            .chain(self.cargo_targets())
    }

    /// Explicit Cargo allocation roots observed in process environments.
    pub fn cargo_targets(&self) -> impl Iterator<Item = &Path> {
        paths(&self.cargo_targets)
    }

    /// Iterate over the observed working directories for the helper protocol.
    pub(crate) fn working_directories(&self) -> impl Iterator<Item = &Path> {
        paths(&self.cwds)
    }

    /// Summarize unreadable processes for callers that repeatedly probe paths.
    pub(crate) fn report_unreadable(&self) {
        let count = self.unreadable_processes.len();
        if count != 0 {
            eprintln!("process inventory: {count} unreadable processes");
        }
    }

    /// Keep a scope with a known live process reference.
    pub fn blocks(&self, scope: &Path) -> bool {
        self.blocking_reason(scope, Path::new(""), &[]).is_some()
    }

    /// Under the target and build locks, require scoped references and verified inventory gaps.
    pub(crate) fn pressure_block(&self, scope: &Path) -> Option<&'static str> {
        if self.own_processes_complete != Some(true) || self.pressure_blocking_pid().is_some() {
            return Some("process_inventory_unreadable");
        }
        self.blocking_reason(scope, Path::new(""), &[])
    }

    /// Report the first unreadable PID whose evidence could not be scoped.
    pub(crate) fn pressure_inventory_error(&self) -> io::Error {
        self.inventory_error(self.pressure_blocking_pid())
    }

    /// Retain the refusal for legacy readers that report a gap without its classification.
    fn pressure_blocking_pid(&self) -> Option<&str> {
        self.blocking_processes
            .first()
            .map(String::as_str)
            .or_else(|| {
                self.unreadable_processes
                    .keys()
                    .find(|&pid| {
                        !self.foreign_unreadable_processes.contains(pid)
                            && !self.scoped_unreadable_processes.contains(pid)
                    })
                    .map(String::as_str)
            })
    }

    /// A hand-writer output can be reclaimed only with complete evidence for its owner.
    pub(crate) fn hand_writer_blocking_reason(
        &self,
        scope: &Path,
        lease: &Path,
        nested: &[PathBuf],
    ) -> Option<&'static str> {
        self.blocking_reason(scope, lease, nested).or_else(|| {
            (self.own_processes_complete != Some(true) || self.cwds.is_empty())
                .then_some("process_inventory_unreadable")
        })
    }

    /// Report the first unreadable task that prevents hand-writer cleanup.
    pub(crate) fn hand_writer_inventory_error(&self) -> io::Error {
        self.inventory_error(self.blocking_processes.first().map(String::as_str))
    }

    /// Keep the inventory reason stable and include the blocking process when known.
    fn inventory_error(&self, pid: Option<&str>) -> io::Error {
        let reason = "process_inventory_unreadable";
        let Some(pid) = pid else {
            return io::Error::other(reason);
        };
        let name = self
            .unreadable_processes
            .get(pid)
            .map_or("unknown", String::as_str);
        io::Error::other(format!("{reason}: PID {pid} ({name})"))
    }

    pub(crate) fn blocking_reason(
        &self,
        scope: &Path,
        lease: &Path,
        nested: &[PathBuf],
    ) -> Option<&'static str> {
        let referenced = paths(&self.cwds)
            .chain(self.cargo_targets())
            .chain(paths(&self.open_paths).filter(|path| *path != lease))
            .any(|path| path.starts_with(scope) && !nested.iter().any(|n| path.starts_with(n)));
        referenced.then_some("busy")
    }
}
