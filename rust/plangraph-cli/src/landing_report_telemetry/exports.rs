//! Open bounded collector exports and retain diagnostics for unresolved references.
use super::read::{Receipt, Reference};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{ErrorKind, Read},
    path::Path,
};

type Exports = (Vec<Receipt>, BTreeMap<Reference, &'static str>);
type Rows = Result<Vec<Value>, &'static str>;
const LIMIT: u64 = 2 * 1024 * 1024;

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
    let mut issues = BTreeMap::new();
    for (source, references) in sources {
        let mut reason = "reference_not_found";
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
                        Err(_) => reason = "source_contains_invalid_rows",
                    }
                }
            }
            Err(error) => reason = error,
        }
        for reference in references.difference(&found) {
            issues.insert((*reference).clone(), reason);
        }
    }
    Ok((receipts, issues))
}

/// Refuse paths outside the index and classify bounded read and parsing failures.
fn read(root: &Path, source: &str) -> Result<Rows, String> {
    let path = match root.join(source).canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Err("source_missing")),
        Err(_) => return Ok(Err("source_unreadable")),
    };
    if !path.starts_with(root) {
        return Err("landing receipt source is outside the index directory".into());
    }
    if !path.is_file() {
        return Ok(Err("source_unreadable"));
    }
    let mut bytes = Vec::new();
    if File::open(path)
        .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut bytes))
        .is_err()
    {
        return Ok(Err("source_unreadable"));
    }
    if bytes.len() as u64 > LIMIT {
        return Ok(Err("source_too_large"));
    }
    Ok(serde_json::from_slice(&bytes).map_err(|_| "source_invalid_json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
        let expected = BTreeMap::from([
            (
                reference("mixed.json", "absent"),
                "source_contains_invalid_rows",
            ),
            (reference("missing.json", "absent"), "source_missing"),
            (reference("invalid.json", "absent"), "source_invalid_json"),
            (reference("large.json", "absent"), "source_too_large"),
            (reference("directory", "absent"), "source_unreadable"),
        ]);
        let (rows, issues) = load(&root, expected.keys().chain([&seen]).collect()).unwrap();
        assert_eq!(issues, expected);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].reference, seen);
    }
}
