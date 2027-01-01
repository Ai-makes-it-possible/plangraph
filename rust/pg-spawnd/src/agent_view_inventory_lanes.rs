//! The OpenCode lanes of one computer, as its lane configuration names them.
use super::super::read;
use super::Inventory;
use crate::agent_view_liveness::{Found, Source};
use serde_json::Value;
use std::{io, path::Path};

impl Inventory<'_> {
    /// Add the record of each configured lane; no configuration means no lanes.
    pub(super) fn lanes(&mut self, home: &Path, records: &mut Vec<Found>) {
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
