//! Report finding transitions while keeping unchanged rows available in their existing stores.
use super::inbox::Store;
use std::collections::BTreeMap;

pub(super) type Rows = BTreeMap<String, String>;

/// Take the current open findings, scoped to the same check as the run.
pub(super) fn findings(store: &Store, now: i64, forced: Option<&str>) -> Result<Rows, String> {
    Ok(store
        .read()?
        .list("overseer", now)
        .into_iter()
        .filter(|row| row.is_open() && row.ack.is_none())
        .filter(|row| forced.is_none_or(|check| row.check == check))
        .map(|row| {
            (
                row.id.clone(),
                format!("{} {} {}", row.id, row.severity.label(), row.summary),
            )
        })
        .collect())
}

/// Print new, changed and ended findings and one count of the unchanged rows.
pub(super) fn changes(old: &Rows, new: &Rows, complete: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let mut unchanged = 0;
    for (key, row) in new {
        match old.get(key) {
            None => lines.push(format!("FINDING new {row}")),
            Some(previous) if previous != row => lines.push(format!("FINDING changed {row}")),
            Some(_) => unchanged += 1,
        }
    }
    if complete {
        for (key, row) in old {
            if !new.contains_key(key) {
                lines.push(format!("FINDING ended {row}"));
            }
        }
    }
    lines.push(format!("FINDINGS unchanged={unchanged}"));
    lines
}

#[cfg(test)]
#[test]
fn repeated_findings_are_counted_and_transitions_are_logged() {
    let first = Rows::from([("a".into(), "error initial".into())]);
    assert_eq!(
        changes(&Rows::new(), &first, true),
        ["FINDING new error initial", "FINDINGS unchanged=0"]
    );
    assert_eq!(changes(&first, &first, true), ["FINDINGS unchanged=1"]);
    assert_eq!(
        changes(&first, &Rows::new(), false),
        ["FINDINGS unchanged=0"]
    );
    let second = Rows::from([
        ("a".into(), "error changed".into()),
        ("b".into(), "error new".into()),
    ]);
    assert_eq!(
        changes(&first, &second, true),
        [
            "FINDING changed error changed",
            "FINDING new error new",
            "FINDINGS unchanged=0"
        ]
    );
    assert_eq!(
        changes(&second, &first, true),
        [
            "FINDING changed error initial",
            "FINDING ended error new",
            "FINDINGS unchanged=0"
        ]
    );
}
