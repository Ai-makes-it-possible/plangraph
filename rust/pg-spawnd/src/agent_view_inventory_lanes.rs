//! Discover local inventory records from state directories and the lane configuration.
use super::super::read;
use super::Inventory;
use crate::agent_view_liveness::{Found, Source};
use serde_json::Value;
use std::{fs, io, path::Path};

impl Inventory<'_> {
    /// Read each source in inventory order, recording failed sources along the way.
    pub(super) fn records(&mut self, home: &Path, state: &Path) -> Vec<Found> {
        let mut records = Vec::new();
        for path in self.list("runs", &state.join("runs")) {
            if fs::metadata(&path).is_ok_and(|m| !m.is_dir()) {
                continue;
            }
            records.extend(self.find("runs", Source::Run, path.join("record.json"), true));
        }
        for path in self.list("sessions", &state.join("sessions")) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name.ends_with(".json") && name != "_counters.json" && !name.ends_with(".ready.json")
            {
                records.extend(self.find("sessions", Source::Session, path, false));
            }
        }
        self.lanes(home, &mut records);
        for path in self.list("claude-jobs", &home.join(".claude/jobs")) {
            if fs::metadata(&path).is_ok_and(|m| !m.is_dir()) {
                continue;
            }
            let path = path.join("state.json");
            records.extend(self.find("claude-jobs", Source::ClaudeJob, path, true));
        }
        records
    }

    /// Add the record of each configured lane; no configuration means no lanes.
    fn lanes(&mut self, home: &Path, records: &mut Vec<Found>) {
        let source = "opencode-lanes";
        let config = match read(&home.join(".config/autoos/oc-l1.json")) {
            Ok(config) => config,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => return self.fail(source, &error),
        };
        let lanes = config.get("lanes").unwrap_or(&config);
        let lanes: Vec<_> = match lanes {
            Value::Object(map) => map.values().collect(),
            Value::Array(array) => array.iter().collect(),
            _ => {
                self.failed.insert((source, "invalid"));
                return;
            }
        };
        self.read = true;
        for lane in lanes {
            if !lane.is_object() {
                self.failed.insert((source, "invalid"));
                continue;
            }
            if let Some(file) = lane["state_file"].as_str() {
                let path = file
                    .strip_prefix("~/")
                    .map(|file| home.join(file))
                    .unwrap_or_else(|| file.into());
                records.extend(self.find(source, Source::Lane, path, false));
            }
        }
    }
}
