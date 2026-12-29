//! Compact owner votes alongside the original seat receipts.
use super::{commit_id, record, write_receipt, Common, Item, Receipt, Step, Vote, MAX_BYTES};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};

const COMPACT_VOTE_BYTES: u64 = 4 * 1024;
pub(super) type CheckedReplace<'a> = dyn Fn(&Path, Option<&[u8]>) -> io::Result<()> + 'a;

/// Sync the candidate before the short journal-serialized check and rename.
pub fn write_vote_checked(
    state: &Path,
    receipt: &Receipt<Vote>,
    check: impl Fn(&Value) -> io::Result<()>,
) -> io::Result<()> {
    if receipt.detail.summary.is_none() {
        return Err(io::Error::other(
            "checked publication requires a compact vote",
        ));
    }
    let replace = |path: &Path, bytes: Option<&[u8]>| {
        let dir = path.parent().unwrap();
        let staged = bytes
            .map(|bytes| {
                let mut file = tempfile::NamedTempFile::new_in(dir)?;
                file.write_all(bytes)?;
                file.as_file().sync_all()?;
                Ok::<_, io::Error>(file.into_temp_path())
            })
            .transpose()?;
        let record = dir.with_file_name("record.json");
        let deadline = Instant::now() + Duration::from_millis(100);
        super::super::lifecycle::try_update(state, &record, |row| {
            check(row)?;
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if let Some(staged) = staged {
                staged.persist(path).map_err(|e| e.error)?;
            }
            Ok(None)
        })
        .map(drop)
    };
    write_receipt(state, receipt, true, Some(&replace))
}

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

    fn valid(&self, common: &Common) -> bool {
        self.summary.as_ref().is_none_or(|summary| {
            let digest = |value: &str| value.len() == 64 && commit_id(value);
            self.seats.is_empty()
                && self.waiting.is_empty()
                && commit_id(&self.head)
                && self.basis.is_object()
                && (common.state != "accepted"
                    || (self.basis["head"] == self.head
                        && ["base", "diff_base", "observed_main"]
                            .into_iter()
                            .all(|field| self.basis[field].as_str().is_some_and(commit_id))))
                && matches!(common.state.as_str(), "accepted" | "refused" | "waiting")
                && digest(&summary.items_sha256)
                && match (&summary.review_run_id, &summary.review_sha256) {
                    (Some(id), Some(sha)) => record::valid_run_id(id) && digest(sha),
                    (None, None) => {
                        summary.reader_families.is_empty()
                            && (common.state == "refused"
                                || common.state == "waiting"
                                    && common.reason.as_deref()
                                        == Some("review replacement pending"))
                    }
                    _ => false,
                }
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
