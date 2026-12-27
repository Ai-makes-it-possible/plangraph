//! Stable feeder pick identity and placed-run authorization.

use super::{nonblank, validate, Item, Pick, Receipt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io;

impl Pick {
    /// Fingerprint the Keeper inputs to selection and the brief, excluding lease bookkeeping.
    pub fn item_start_digest(row: &Value) -> String {
        let fields = [
            "state",
            "depends_on",
            "prerequisites_reviewed",
            "prerequisites",
            "operator",
            "waits_on_operator",
            "wish",
            "serves",
            "title",
            "description",
            "note",
            "done_criteria",
            "files",
            "priority",
            "review_tier",
            "risk_tags",
            "pr_state",
            "pr",
            "pr_url",
            "pr_number",
            "pull_request",
            "open_pr",
            "ci_fix",
            "in_merge_batch",
            "merge_batch",
            "category",
        ];
        let mut inputs = json!(fields.map(|field| &row[field]));
        inputs.sort_all_objects();
        format!("{:x}", Sha256::digest(inputs.to_string()))
    }

    /// Require the selected revision on a first dispatch and the selected inputs on a retry.
    pub fn matches_item(&self, item: &Item, row: &Value) -> bool {
        match (&self.previous_unstarted_run, &self.item_start_digest) {
            (Some(_), Some(expected)) => Self::item_start_digest(row) == *expected,
            _ => row["updated_at"] == item.revision,
        }
    }
}

impl Receipt<Pick> {
    /// Identify the immutable pick across the feeder and the placed launcher's receipts.
    pub fn pick_digest(&self) -> String {
        let pins = json!([
            self.common.schema,
            self.common.batch_id,
            self.common.repository,
            self.common.items,
            self.detail.wish,
            self.detail.card_digest,
            self.detail.brief_digest,
            self.detail.created,
            self.detail.expires,
        ]);
        let mut digest = Sha256::new();
        digest.update(pins.to_string());
        if let Some(item) = &self.detail.item_start_digest {
            digest.update(item);
        }
        format!("{:x}", digest.finalize())
    }

    /// Validate the sender's authorization and bind the immutable pick to its placed run.
    pub fn authorize(&self, run: &str) -> io::Result<Self> {
        validate(self, &self.common.batch_id)?;
        if self.common.state != "picked"
            || self.common.attempt != 1
            || !(self.detail.created..self.detail.expires).contains(&self.common.time)
            || !nonblank(&self.detail.start_given_by)
            || crate::redact::redact(&self.detail.start_given_by) != self.detail.start_given_by
        {
            return Err(io::Error::other("invalid pick start authorization"));
        }
        let mut receipt = self.clone();
        receipt.common.writer_run_id = run.into();
        validate(&receipt, run)?;
        Ok(receipt)
    }
}
