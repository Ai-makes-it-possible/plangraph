//! Compact owner votes alongside the original seat receipts.
use super::{commit_id, record, Common, Item, Receipt, Step, Vote, MAX_BYTES};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const COMPACT_VOTE_BYTES: u64 = 4 * 1024;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct VoteSummary {
    pub items_sha256: String,
    pub writer_families: Vec<String>,
    pub reader_families: BTreeMap<String, ReaderFamily>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_run_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct ReaderFamily {
    pub seats: u64,
    pub accepted: u64,
    pub high: u64,
    pub med: u64,
    pub low: u64,
}

impl VoteSummary {
    /// Bind the ordered roster without repeating every item and revision in the vote.
    pub fn items_digest(items: &[Item]) -> String {
        crate::review_split::digest(&serde_json::to_vec(items).expect("string-only roster"))
    }
}

impl Step for Vote {
    const FILE: &'static str = "vote.json";
    const GOOD: &'static [&'static str] = &["accepted"];

    /// The compact form stores one reference and counters in place of seat bodies.
    fn valid(&self, common: &Common) -> bool {
        self.summary.as_ref().is_none_or(|summary| {
            let digest = |value: &str| {
                value.len() == 64
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            };
            self.seats.is_empty()
                && self.waiting.is_empty()
                && commit_id(&self.head)
                && self.basis.is_object()
                && matches!(common.state.as_str(), "accepted" | "refused" | "waiting")
                && digest(&summary.items_sha256)
                && summary
                    .review_sha256
                    .as_deref()
                    .map_or(common.state != "accepted", digest)
                && summary.review_run_id.as_deref().map_or_else(
                    || common.state == "refused" && summary.reader_families.is_empty(),
                    record::valid_run_id,
                )
                && summary
                    .reader_families
                    .values()
                    .all(|family| family.accepted <= family.seats)
        })
    }

    /// Compact votes carry a roster digest in place of the item array.
    fn items_digest(&self) -> Option<&str> {
        self.summary
            .as_ref()
            .map(|summary| summary.items_sha256.as_str())
    }
}

/// Bind both forms of a vote to the same ordered roster on replacement.
pub(super) fn same_items<T: Step>(left: &Receipt<T>, right: &Receipt<T>) -> bool {
    match (left.detail.items_digest(), right.detail.items_digest()) {
        (None, None) => left.common.items == right.common.items,
        (Some(a), Some(b)) => a == b,
        (Some(digest), None) => digest == VoteSummary::items_digest(&right.common.items),
        (None, Some(digest)) => digest == VoteSummary::items_digest(&left.common.items),
    }
}

/// Compact votes have their own limit within the unchanged chain budget.
pub(super) fn size_limit(detail: &impl Step) -> u64 {
    detail
        .items_digest()
        .map_or(MAX_BYTES, |_| COMPACT_VOTE_BYTES)
}
