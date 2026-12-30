//! Select unstarted work backed by verified operator decisions.
use chrono::DateTime;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const TWO_DAYS: i64 = 48 * 60 * 60;

/// The keeper evidence for an operator order that has not started.
pub struct Order {
    pub key: String,
    pub decision: String,
    pub ordered_at: i64,
}

/// Extract unique entries with an OPERATOR authority token from a named By column.
fn operator_decisions(text: &str) -> Result<BTreeSet<String>, String> {
    let mut fenced = false;
    let historical = text.lines().filter(|line| {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
        }
        !fenced
    });
    let historical = operator_occurrences(historical);
    let validated = operator_occurrences(crate::review_split::decision_lines(text)?.into_iter());
    Ok(validated
        .into_iter()
        .filter_map(|(id, occurrence)| (historical.get(&id) == Some(&occurrence)).then_some(id))
        .collect())
}

fn operator_occurrences<'a>(lines: impl Iterator<Item = &'a str>) -> BTreeMap<String, usize> {
    let mut author_column = None;
    let mut seen = BTreeSet::new();
    let mut operator = BTreeMap::new();
    for line in lines {
        let line = line.trim();
        if !line.starts_with('|') {
            continue;
        }
        let cols: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
        if cols
            .get(2)
            .is_some_and(|cell| cell.eq_ignore_ascii_case("decision"))
        {
            author_column = cols.iter().position(|name| name.eq_ignore_ascii_case("by"));
            continue;
        }
        let Some(id) = cols.first().filter(|id| {
            id.strip_prefix("D-")
                .is_some_and(|number| number.parse::<u64>().is_ok())
        }) else {
            continue;
        };
        if !seen.insert(*id) {
            operator.remove(*id);
            continue;
        }
        if author_column
            .and_then(|column| cols.get(column))
            .is_some_and(|by| {
                by.split([',', '+'])
                    .any(|token| token.trim().eq_ignore_ascii_case("operator"))
            })
        {
            operator.insert((*id).to_owned(), line.as_ptr() as usize);
        }
    }
    operator
}

fn evidence_time(evidence: &Value, authorities: &BTreeSet<String>) -> Option<(i64, String)> {
    let id = evidence["ref"]["id"].as_str()?;
    if evidence["kind"] != "decision"
        || !authorities.contains(id)
        || !(evidence["verified"] == true || evidence["verified"].as_i64() == Some(1))
    {
        return None;
    }
    let at = DateTime::parse_from_rfc3339(evidence["at"].as_str()?)
        .ok()?
        .timestamp();
    Some((at, id.to_owned()))
}

/// Find work with a verified operator order and no recorded start.
pub fn unstarted(snapshot: &Value, decision_log: &str, now: i64) -> Result<Vec<Order>, String> {
    let authorities = operator_decisions(decision_log)?;
    let items = snapshot["items"]
        .as_array()
        .ok_or("retirement snapshot has no items")?;
    let activity = snapshot["activity"]
        .as_array()
        .ok_or("retirement snapshot has no activity")?;
    let started: BTreeSet<_> = activity
        .iter()
        .filter(|entry| entry["state"] == "running")
        .filter_map(|entry| entry["key"].as_str())
        .collect();
    Ok(items
        .iter()
        .filter_map(|item| {
            let key = item["key"].as_str()?;
            if !matches!(item["state"].as_str(), Some("open" | "ready" | "claimed"))
                || started.contains(key)
                || item["run_ids"]
                    .as_object()
                    .is_some_and(|runs| !runs.is_empty())
                || item["run_ids"]
                    .as_array()
                    .is_some_and(|runs| !runs.is_empty())
            {
                return None;
            }
            let (at, id) = item["evidence"]
                .as_array()?
                .iter()
                .filter_map(|evidence| evidence_time(evidence, &authorities))
                .max()?;
            if now.saturating_sub(at) < TWO_DAYS {
                return None;
            }
            Some(Order {
                key: key.to_owned(),
                decision: id,
                ordered_at: at,
            })
        })
        .collect())
}

#[cfg(test)]
#[test]
fn operator_order_requires_exact_visibility_and_uniqueness_in_both_views() {
    let header = "| Id | Project | Decision | By |\n";
    let row = "| D-42 | demo | Start this lane. | operator |\n";
    assert_eq!(
        operator_decisions(&format!("{header}{row}")).unwrap(),
        BTreeSet::from(["D-42".into()])
    );
    let duplicate = format!("{header}{row}~~~\n```\n{row}~~~\n");
    assert!(operator_decisions(&duplicate).unwrap().is_empty());
    let hidden = format!("{header}~~~\n```\n~~~\n{row}");
    assert!(operator_decisions(&hidden).unwrap().is_empty());
}
