//! Open bounded collector exports and retain diagnostics for unresolved references.
use super::read::{Receipt, Reference};
use crate::keeper_events::{bounded_json, JsonInputError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::ErrorKind,
    path::Path,
};

type Exports = (Vec<Receipt>, Vec<ReceiptIssue>);
type Rows = Result<Vec<Value>, ReceiptIssueReason>;
const LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Deserialize, Eq, PartialEq, Serialize, Debug)]
pub(super) struct ReceiptIssue {
    pub reference: Reference,
    pub reason: ReceiptIssueReason,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize, Debug)]
#[serde(rename_all = "snake_case")]
pub(super) enum ReceiptIssueReason {
    ReferenceNotFound,
    SourceMissing,
    SourceUnreadable,
    SourceTooLarge,
    SourceInvalidJson,
    SourceContainsInvalidRows,
}

impl From<JsonInputError> for ReceiptIssueReason {
    /// Classify a JSON read failure as part of the receipt export evidence.
    fn from(error: JsonInputError) -> Self {
        match error {
            JsonInputError::Read => Self::SourceUnreadable,
            JsonInputError::TooLarge => Self::SourceTooLarge,
            JsonInputError::InvalidJson => Self::SourceInvalidJson,
        }
    }
}

/// Load each source once and distinguish a missing row from a broken export.
pub(super) fn load(root: &Path, requested: BTreeSet<&Reference>) -> Result<Exports, String> {
    let mut sources = BTreeMap::<&str, BTreeSet<&Reference>>::new();
    for reference in requested {
        sources
            .entry(&reference.source)
            .or_default()
            .insert(reference);
    }
    let mut receipts = Vec::new();
    let mut issues = Vec::new();
    for (source, references) in sources {
        let mut reason = ReceiptIssueReason::ReferenceNotFound;
        let mut found = BTreeSet::new();
        match read(root, source)? {
            Ok(rows) => {
                for row in rows {
                    match serde_json::from_value::<Receipt>(row) {
                        Ok(receipt) => {
                            if let Some(reference) = references.get(&receipt.reference) {
                                found.insert(*reference);
                                receipts.push(receipt);
                            }
                        }
                        Err(_) => reason = ReceiptIssueReason::SourceContainsInvalidRows,
                    }
                }
            }
            Err(error) => reason = error,
        }
        issues.extend(
            references
                .difference(&found)
                .map(|&reference| ReceiptIssue {
                    reference: reference.clone(),
                    reason,
                }),
        );
    }
    Ok((receipts, issues))
}

/// Refuse paths outside the index and classify bounded read and parsing failures.
fn read(root: &Path, source: &str) -> Result<Rows, String> {
    let path = match root.join(source).canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(Err(ReceiptIssueReason::SourceMissing))
        }
        Err(_) => return Ok(Err(ReceiptIssueReason::SourceUnreadable)),
    };
    if !path.starts_with(root) {
        return Err("landing receipt source is outside the index directory".into());
    }
    if !path.is_file() {
        return Ok(Err(ReceiptIssueReason::SourceUnreadable));
    }
    Ok(File::open(path)
        .map_err(|_| ReceiptIssueReason::SourceUnreadable)
        .and_then(|file| bounded_json(file, LIMIT).map_err(Into::into)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use ReceiptIssueReason::*;

    /// Keep malformed rows from hiding valid siblings and report why each export failed.
    #[test]
    fn telemetry_receipt_export_coverage() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::write(root.join("invalid.json"), b"{").unwrap();
        fs::create_dir(root.join("directory")).unwrap();
        File::create(root.join("large.json"))
            .unwrap()
            .set_len(LIMIT + 1)
            .unwrap();
        fs::write(
            root.join("mixed.json"),
            br#"[9,{"kind":"stage","source":"mixed.json","id":"seen"}]"#,
        )
        .unwrap();
        let reference = |source: &str, id: &str| Reference {
            kind: "stage".into(),
            source: source.into(),
            id: id.into(),
        };
        let seen = reference("mixed.json", "seen");
        let expected = [
            (reference("directory", "absent"), SourceUnreadable),
            (reference("invalid.json", "absent"), SourceInvalidJson),
            (reference("large.json", "absent"), SourceTooLarge),
            (reference("missing.json", "absent"), SourceMissing),
            (reference("mixed.json", "absent"), SourceContainsInvalidRows),
        ]
        .map(|(reference, reason)| ReceiptIssue { reference, reason });
        let (rows, issues) = load(
            &root,
            expected
                .iter()
                .map(|issue| &issue.reference)
                .chain([&seen])
                .collect(),
        )
        .unwrap();
        assert_eq!(issues, expected);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].reference, seen);
    }
}
