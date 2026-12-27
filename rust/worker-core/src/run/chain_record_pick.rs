//! Stable feeder pick identity and placed-run authorization.

use super::{nonblank, validate, Pick, Receipt};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::io;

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
        format!("{:x}", Sha256::digest(pins.to_string()))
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
