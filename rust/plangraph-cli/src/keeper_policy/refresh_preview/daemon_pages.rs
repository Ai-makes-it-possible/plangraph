//! Accumulate the verified dispositions from successive Keeper close pages.
use super::Result;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Pages {
    pub(super) closed: BTreeSet<String>,
    pub(super) pending: BTreeSet<String>,
    pub(super) listed: Vec<Value>,
    pub(super) would_close: Vec<Value>,
    pub(super) deployments: Vec<Value>,
    pub(super) parts: Vec<Value>,
    pub(super) errors: BTreeMap<String, Value>,
}

impl Pages {
    /// Accumulate one validated Keeper reply into the pass's result.
    pub(super) fn add(&mut self, page: &Value) -> Result<()> {
        let rows = |field: &str| {
            page[field]
                .as_array()
                .ok_or_else(|| format!("Keeper close reply omitted {field}"))
        };
        for row in rows("closed")? {
            let key = row["key"]
                .as_str()
                .ok_or("Keeper close reply omitted a key")?;
            self.closed.insert(key.to_owned());
            self.pending.remove(key);
        }
        for field in ["listed", "deployment_pending", "parts", "would_close"] {
            for row in rows(field)? {
                let key = row["key"]
                    .as_str()
                    .ok_or("Keeper close reply omitted a key")?;
                if !self.closed.contains(key) {
                    self.pending.insert(key.to_owned());
                }
            }
        }
        self.listed.extend_from_slice(rows("listed")?);
        self.deployments
            .extend_from_slice(rows("deployment_pending")?);
        self.parts.extend_from_slice(rows("parts")?);
        self.would_close.extend_from_slice(rows("would_close")?);
        if let Some(errors) = page["scan_errors"].as_object() {
            self.errors.extend(errors.clone());
        }
        Ok(())
    }
}
