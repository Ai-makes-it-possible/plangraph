use super::{close_scope, landing_rows, LandingRows};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
pub(super) struct Item {
    key: String,
    project: String,
}

#[derive(Deserialize)]
pub(super) struct Proof {
    pr: Option<u64>,
    head: String,
}

#[derive(Deserialize)]
pub(super) struct Landing {
    book: Book,
    texts: BTreeMap<String, Option<String>>,
}

#[derive(Deserialize)]
struct Book {
    index: BTreeMap<String, Vec<String>>,
}

type Rows = BTreeMap<String, Vec<String>>;

fn canonical_id(id: &str) -> Option<String> {
    let id = id.trim().to_ascii_uppercase();
    let digits = id.strip_prefix("D-").unwrap_or(&id);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let digits = digits.trim_start_matches('0');
    Some(format!(
        "D-{}",
        if digits.is_empty() { "0" } else { digits }
    ))
}

pub(super) fn close_decision((id, rows): (Value, Rows)) -> Value {
    let row = id
        .as_str()
        .and_then(canonical_id)
        .and_then(|id| rows.get(&id));
    json!(close_scope::closes(
        row.into_iter()
            .flatten()
            .filter_map(|line| line.split('|').nth(3))
    ))
}

/// Resolve fields only from one row with an unambiguous column header.
pub(super) fn fields((id, document): (Value, String)) -> Value {
    let Some(id) = id.as_str().and_then(canonical_id) else {
        return json!({});
    };
    let mut header = Vec::new();
    let mut found = None;
    for line in super::go_document::prose_lines(&document) {
        let cells: Vec<_> = line
            .trim()
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cells
            .get(2)
            .is_some_and(|cell| cell.eq_ignore_ascii_case("decision"))
        {
            header = cells.iter().map(|cell| cell.to_lowercase()).collect();
            if header.iter().collect::<BTreeSet<_>>().len() != header.len() {
                header.clear();
            }
        }
        if super::go_document::decision_row(line).is_some_and(|(row_id, _)| row_id == id) {
            if found.is_some() {
                return json!({});
            }
            found = Some(if header.len() == cells.len() {
                json!(header
                    .iter()
                    .cloned()
                    .zip(cells)
                    .collect::<BTreeMap<_, _>>())
            } else {
                json!({})
            });
        }
    }
    found.unwrap_or_else(|| json!({}))
}

pub(super) fn landing(
    (item, merge_project, proofs, snapshot): (Item, String, Vec<Proof>, Option<Landing>),
) -> Vec<Value> {
    let Some(snapshot) = snapshot else {
        return Vec::new();
    };
    let bare = item
        .key
        .rsplit_once(':')
        .map_or(item.key.as_str(), |(_, bare)| bare);
    let index = &snapshot.book.index;
    let mut ids = BTreeSet::new();
    ids.extend(index.get(&item.key).into_iter().flatten());
    if bare.len() >= 6 && bare.contains('-') {
        ids.extend(index.get(bare).into_iter().flatten());
    }
    let mut ids: Vec<_> = ids.into_iter().collect();
    ids.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
    landing_rows(LandingRows {
        key: item.key,
        projects: BTreeSet::from([item.project, merge_project])
            .into_iter()
            .collect(),
        candidates: ids
            .into_iter()
            .map(|id| (id.clone(), snapshot.texts.get(id).cloned().flatten()))
            .collect(),
        proofs: proofs
            .into_iter()
            .map(|proof| (proof.pr, proof.head))
            .collect(),
    })
}
