//! The immutable inputs held by a feeder pick.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub mod booking;

/// The Keeper item at the selection boundary.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub key: String,
    pub epoch: u64,
    pub revision: String,
}

/// The content of the landed spec packet, pinned to a commit.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub path: String,
    pub digest: String,
    pub commit: String,
}

/// All inputs to a later dispatch, fixed before the pick is published.
#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Pick {
    pub id: String,
    pub items: Vec<Item>,
    pub spec: Spec,
    pub made: i64,
    pub valid_until: i64,
    pub wish: String,
    // The card carries run kind, writer cap and the complete batch steps.
    pub card: Value,
    pub brief: String,
}

/// The payload and its stable digest are persisted in the same atomic record.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Sealed {
    pub pick: Option<Pick>,
    #[serde(default)]
    pub observed: Option<DateTime<Utc>>,
    #[serde(default)]
    pub reason: Option<String>,
    pub digest: String,
}

/// Fingerprint a structured value with canonical object ordering.
pub fn content_digest(mut value: Value) -> String {
    value.sort_all_objects();
    format!("{:x}", Sha256::digest(value.to_string()))
}

impl Sealed {
    /// Seal the observation and either its pick or its withdrawal reason.
    pub fn new(observed: DateTime<Utc>, selection: Result<Pick, &str>) -> Self {
        let (pick, reason) = match selection {
            Ok(pick) => (Some(pick), None),
            Err(reason) => (None, Some(reason.to_owned())),
        };
        let mut record = Self {
            pick,
            observed: Some(observed),
            reason,
            digest: String::new(),
        };
        record.digest = record.fingerprint();
        record
    }

    /// Validate every field before using the observation or its payload.
    pub fn open(self) -> Result<Self, &'static str> {
        if self.pick.is_some() == self.reason.is_some()
            || (self.observed.is_none() && self.reason.is_some())
            || self.digest != self.fingerprint()
        {
            return Err("pick_digest_changed");
        }
        Ok(self)
    }

    /// Accept the original pick-only seal until the next observed tick replaces it.
    fn fingerprint(&self) -> String {
        match self.observed {
            Some(observed) => content_digest(json!([observed, self.pick, self.reason])),
            None => content_digest(json!(self.pick)),
        }
    }
}

#[cfg(test)]
mod receipt_fixture;
