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
    /// General absolute command arguments from a completed version 2 scan.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) absolute_arguments: BTreeSet<Vec<u8>>,
    /// At least one readable argument with parent components could not be resolved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) unresolved_argument: bool,
    /// The ordinary inventory fit, but its scoped argument data exceeded the reply budget.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) argument_overflow: bool,
    /// Whether a readable process name identified a live build.
    #[serde(default)]
    pub(crate) building: bool,
    /// Process IDs and names that the observable inventory could only partially inspect.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unreadable_processes: BTreeMap<String, String>,
    /// Unreadable PIDs whose effective user is known to differ from the cleanup user's.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) foreign_unreadable_processes: BTreeSet<String>,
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
            absolute_arguments: BTreeSet::new(),
            unresolved_argument: false,
            argument_overflow: false,
            building: false,
            unreadable_processes: BTreeMap::new(),
            foreign_unreadable_processes: BTreeSet::new(),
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
        self.absolute_arguments.append(&mut row.absolute_arguments);
        self.unresolved_argument |= row.unresolved_argument;
        self.building |= row.building;
        self.own_processes_complete = self
            .own_processes_complete
            .zip(row.own_processes_complete)
            .map(|(complete, next)| complete && next);
        self.unreadable_processes
            .append(&mut row.unreadable_processes);
        self.foreign_unreadable_processes
            .append(&mut row.foreign_unreadable_processes);
        self.blocking_processes.append(&mut row.blocking_processes);
    }

    /// Decode and validate the path inventory returned by a process reader.
    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        let rows: Self = serde_json::from_slice(bytes).map_err(|_| invalid_inventory())?;
        if !matches!(rows.version, 1 | 2)
            || (rows.argument_overflow
                && (rows.version != 1
                    || !rows.absolute_arguments.is_empty()
                    || rows.unresolved_argument))
            || rows
                .references()
                .chain(paths(&rows.absolute_arguments))
                .any(|path| {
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

    /// Keep existing scoped paths and advertise argument support after a bounded scan.
    pub(crate) fn finish_argument_scan(&mut self, roots: &[PathBuf]) -> io::Result<()> {
        self.absolute_arguments.retain(|bytes| {
            let path = Path::new(OsStr::from_bytes(bytes));
            // A root that is gone (output parked away from it) keeps every argument into it.
            roots
                .iter()
                .any(|root| path.starts_with(root) && (!root.exists() || path.exists()))
        });
        self.version = 2;
        // The process reader prints a trailing newline inside the capture limit.
        if serde_json::to_vec(self)?.len() >= crate::host_command::DEFAULT_CAPTURE_LIMIT {
            self.version = 1;
            self.absolute_arguments.clear();
            self.unresolved_argument = false;
            self.argument_overflow = true;
        }
        Ok(())
    }

    /// Version 1 preserves the legacy scheduled cleanup policy.
    pub(crate) fn has_argument_scan(&self) -> bool {
        self.version == 2
    }

    /// Count unreadable tasks except those known to belong to another account.
    pub(crate) fn unreadable_own_count(&self) -> usize {
        self.unreadable_processes
            .keys()
            .filter(|pid| !self.foreign_unreadable_processes.contains(*pid))
            .count()
    }

    /// Confirm enumeration completed and found at least one process.
    pub(crate) fn usable_argument_scan(&self) -> bool {
        self.has_argument_scan()
            && self.own_processes_complete.is_some()
            && (self.references().next().is_some()
                || !self.absolute_arguments.is_empty()
                || !self.unreadable_processes.is_empty())
    }

    /// Protect output from readable evidence, including an ambiguous parent-relative argument.
    pub(crate) fn argument_scan_blocks(&self, scope: &Path) -> bool {
        self.unresolved_argument
            || self.blocks(scope)
            || paths(&self.absolute_arguments).any(|path| path.starts_with(scope))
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

    /// Under the target and build locks, only verified foreign gaps are admissible.
    pub(crate) fn pressure_block(&self, scope: &Path) -> Option<&'static str> {
        if !self.complete_for_hygiene() {
            return Some("process_inventory_unreadable");
        }
        self.blocking_reason(scope, Path::new(""), &[])
    }

    pub(crate) fn complete_for_hygiene(&self) -> bool {
        self.own_processes_complete == Some(true)
            && self
                .unreadable_processes
                .keys()
                .all(|pid| self.foreign_unreadable_processes.contains(pid))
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
        let reason = "process_inventory_unreadable";
        let Some(pid) = self.blocking_processes.first() else {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Large argument lists keep only distinct, component-wise matches for the configured roots.
    #[test]
    fn scheduled_argument_reply_keeps_distinct_paths_in_scope() {
        let temp = tempfile::tempdir().unwrap();
        let writer = temp.path().join("writers");
        let second = temp.path().join("second");
        let unrelated = temp.path().join("writers-unrelated");
        fs::create_dir_all(writer.join("clone/target")).unwrap();
        fs::create_dir(&second).unwrap();
        fs::create_dir(&unrelated).unwrap();
        let matching = [
            writer.clone(),
            writer.join("clone/target/object"),
            second.join("target"),
        ];
        fs::write(&matching[1], b"").unwrap();
        fs::write(&matching[2], b"").unwrap();
        let outside = unrelated.join("outside");
        fs::write(&outside, b"").unwrap();
        let mut rows = HygieneInventory::default();
        rows.absolute_arguments
            .insert(outside.into_os_string().into_encoded_bytes());
        for index in 0..350 {
            rows.absolute_arguments.insert(
                unrelated
                    .join(format!("{index}/{}", "x".repeat(1024)))
                    .into_os_string()
                    .into_encoded_bytes(),
            );
            rows.absolute_arguments.extend(
                matching
                    .iter()
                    .map(|path| path.as_os_str().as_encoded_bytes().to_vec()),
            );
        }
        rows.finish_argument_scan(&[writer, second]).unwrap();
        let decoded = HygieneInventory::decode(&serde_json::to_vec(&rows).unwrap()).unwrap();
        assert!(decoded.has_argument_scan());
        assert!(!decoded.argument_overflow);
        assert_eq!(
            decoded.absolute_arguments,
            matching
                .into_iter()
                .map(|path| path.into_os_string().into_encoded_bytes())
                .collect()
        );
    }

    /// An argument into a root that parking vacated stays evidence; an unknown name in a live root goes.
    #[test]
    fn an_argument_into_a_vacated_root_stays_evidence() {
        let temp = tempfile::tempdir().unwrap();
        let live = temp.path().join("live");
        fs::create_dir(&live).unwrap();
        let vacated = temp.path().join("vacated");
        let mut rows = HygieneInventory::default();
        for path in [
            vacated.join("debug/artifact"),
            live.join("unknown"),
            live.clone(),
        ] {
            rows.absolute_arguments
                .insert(path.into_os_string().into_encoded_bytes());
        }
        rows.finish_argument_scan(&[live.clone(), vacated.clone()])
            .unwrap();
        assert_eq!(
            rows.absolute_arguments,
            [
                vacated
                    .join("debug/artifact")
                    .into_os_string()
                    .into_encoded_bytes(),
                live.into_os_string().into_encoded_bytes(),
            ]
            .into()
        );
    }

    /// A sized-down reply carries every version 1 field and exactly one overflow field.
    #[test]
    fn scheduled_argument_reply_keeps_version_one_inventory_on_overflow() {
        let temp = tempfile::tempdir().unwrap();
        let writer = temp.path().join("writers");
        let long = "x".repeat(210);
        let directory = (0..5).fold(writer.clone(), |path, _| path.join(&long));
        fs::create_dir_all(&directory).unwrap();
        let mut rows = HygieneInventory::default();
        rows.cwds.insert(b"/work".to_vec());
        rows.open_paths.insert(b"/lib/file".to_vec());
        rows.cargo_targets.insert(b"/other/cache".to_vec());
        rows.unreadable_processes.insert("20".into(), "task".into());
        rows.own_processes_complete = Some(false);
        let mut expected = serde_json::to_value(&rows).unwrap();
        expected["argument_overflow"] = serde_json::json!(true);
        for index in 0..350 {
            let artifact = directory.join(index.to_string());
            fs::write(&artifact, b"").unwrap();
            rows.absolute_arguments
                .insert(artifact.into_os_string().into_encoded_bytes());
        }
        rows.unresolved_argument = true;
        rows.finish_argument_scan(&[writer]).unwrap();
        let reply = serde_json::to_vec(&rows).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&reply).unwrap(),
            expected
        );
        let decoded = HygieneInventory::decode(&reply).unwrap();
        assert!(decoded.argument_overflow);
        assert!(!decoded.usable_argument_scan());
    }
}
