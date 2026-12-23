//! Read md-sync's batch and decision row: which decision-only closes it held, and whether the
//! row itself says that nothing ships.
use serde_json::{json, Value};
use std::{collections::BTreeSet, sync::LazyLock};

/// A move to review that md-sync planned for a decision-only close and left without the close.
pub(super) struct Held {
    /// The position of the move in the batch.
    pub(super) index: usize,
    pub(super) key: String,
    pub(super) decision: String,
}

/// The note md-sync writes on that move is exactly `router D-n: Closes <key>`; a commit token or
/// `(no sha)` after it marks a code item, which stays with the merged-commit route.
pub(super) fn held(ops: &[Value]) -> Vec<Held> {
    ops.iter()
        .enumerate()
        .filter_map(|(index, op)| {
            if op["op"] != "legacy_state" || op["state"] != "in_review" {
                return None;
            }
            let key = op["key"].as_str()?;
            let (decision, closes) = op["note"]
                .as_str()?
                .strip_prefix("router ")?
                .split_once(": ")?;
            let number = decision.strip_prefix("D-")?;
            let closed = ops
                .iter()
                .any(|op| op["op"] == "close_on_decision" && op["key"] == key);
            (!number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit())
                && closes == format!("Closes {key}")
                && !closed)
                .then(|| Held {
                    index,
                    key: key.to_owned(),
                    decision: decision.to_owned(),
                })
        })
        .collect()
}

/// The reason of a `no deploy needed: <reason>` statement in the decision cell, up to the next
/// `Word:` keyword.
pub(super) fn reason(cell: &str) -> Option<String> {
    static STATEMENT: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)\bno deploy needed:").unwrap());
    static KEYWORD: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?:^|\s)[A-Za-z-]+:(?:\s|$)").unwrap());
    let rest = &cell[STATEMENT.find(cell)?.end()..];
    let end = KEYWORD.find(rest).map_or(rest.len(), |found| found.start());
    let reason = rest[..end].trim().trim_end_matches(['.', ';', ',']).trim();
    reason
        .chars()
        .any(char::is_alphanumeric)
        .then(|| reason.to_owned())
}

/// Put each item's new note before its move and the decision evidence and close after it.
/// The second value holds the positions of the added ops.
pub(super) fn with_close(ops: &[Value], adds: &[(&Held, String)]) -> (Vec<Value>, BTreeSet<usize>) {
    let mut out = Vec::new();
    let mut added = BTreeSet::new();
    for (index, op) in ops.iter().enumerate() {
        let add = adds.iter().find(|(held, _)| held.index == index);
        let Some((held, note)) = add else {
            out.push(op.clone());
            continue;
        };
        // An edit md-sync already planned for the item carries the note; no second edit is needed.
        match out
            .iter_mut()
            .find(|op: &&mut Value| op["op"] == "edit" && op["key"] == held.key.as_str())
        {
            Some(edit) => edit["fields"]["note"] = json!(note),
            None => {
                added.insert(out.len());
                out.push(json!({"op": "edit", "key": held.key, "fields": {"note": note}}));
            }
        }
        out.push(op.clone());
        for op in [
            json!({"op": "add_evidence", "key": held.key, "kind": "decision",
                   "ref": {"id": held.decision}}),
            json!({"op": "close_on_decision", "key": held.key}),
        ] {
            added.insert(out.len());
            out.push(op);
        }
    }
    (out, added)
}
