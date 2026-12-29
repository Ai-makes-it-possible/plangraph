//! The immutable inputs held by a feeder pick.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// The Keeper item at the selection boundary.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub key: String,
    pub epoch: u64,
    pub revision: String,
}

/// The content of the landed spec and its card, pinned to a commit.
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
    pub pick: Pick,
    pub digest: String,
}

/// Fingerprint a structured value with canonical object ordering.
pub fn content_digest(mut value: Value) -> String {
    value.sort_all_objects();
    format!("{:x}", Sha256::digest(value.to_string()))
}

impl Sealed {
    /// Seal the entire payload with one digest.
    pub fn new(pick: Pick) -> Self {
        let digest = content_digest(json!(pick));
        Self { pick, digest }
    }

    /// Validate every pinned field before using the payload.
    pub fn open(self) -> Result<Pick, &'static str> {
        if self.digest != content_digest(json!(self.pick)) {
            return Err("pick_digest_changed");
        }
        Ok(self.pick)
    }
}
