//! Preserve unchanged pairs when the Store replaces a checked dependency list.
use pyo3::prelude::*;
use std::collections::BTreeSet;

pub(super) struct EdgeEdit {
    source: String,
    retained: BTreeSet<String>,
    removed: BTreeSet<String>,
}

pub(super) enum Rewrite {
    Original,
    Skip,
    Delete { sql: String, keys: Vec<String> },
}

impl EdgeEdit {
    /// Retain the exact pairs common to the old and proposed lists.
    pub(super) fn new(source: &str, current: BTreeSet<String>, next: BTreeSet<String>) -> Self {
        Self {
            source: source.into(),
            retained: current.intersection(&next).cloned().collect(),
            removed: current.difference(&next).cloned().collect(),
        }
    }

    /// Restrict the Store's replacement statements to the staged source and changed pairs.
    pub(super) fn rewrite(
        &self,
        sql: &str,
        params: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Rewrite> {
        let (Some(params), true) = (
            params,
            matches!(
                sql,
                "DELETE FROM EDGES WHERE SRC=?"
                    | "INSERT INTO EDGES(SRC,DST,REL) VALUES(?,?, 'DEPENDS_ON')"
            ),
        ) else {
            return Ok(Rewrite::Original);
        };
        if params.get_item(0)?.extract::<String>()? != self.source {
            return Ok(Rewrite::Original);
        }
        if sql.starts_with("INSERT") {
            let target = params.get_item(1)?.extract::<String>()?;
            return Ok(if self.retained.contains(&target) {
                Rewrite::Skip
            } else {
                Rewrite::Original
            });
        }
        if self.removed.is_empty() {
            return Ok(Rewrite::Skip);
        }
        let placeholders = vec!["?"; self.removed.len()].join(",");
        let keys = std::iter::once(self.source.clone())
            .chain(self.removed.iter().cloned())
            .collect();
        let sql = format!("DELETE FROM edges WHERE src=? AND dst IN ({placeholders})");
        Ok(Rewrite::Delete { sql, keys })
    }
}
