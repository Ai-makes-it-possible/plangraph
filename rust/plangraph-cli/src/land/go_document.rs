//! GO evidence indexed by decision id for keeper document snapshots.

use crate::decision_ledger::DecisionLog;
use regex::Regex;
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use super::go_statement::{full_head, pull_request, ruling};

#[derive(Serialize)]
pub(super) struct GoRow {
    statement: String,
    prefix: Option<String>,
    keys: Option<Vec<String>>,
    pr: Option<u64>,
    pr_project: Option<String>,
    head: Option<String>,
}

/// Index unique GO rulings in prose decision rows. Duplicate ids cannot bind evidence.
pub(super) fn rows(document: &str) -> Result<BTreeMap<String, GoRow>, String> {
    let log = DecisionLog::parse(document)?;
    let mut seen = HashSet::new();
    let mut rows = BTreeMap::new();
    for line in log.lines() {
        let Some((id, cells)) = line
            .strip_prefix("| D-")
            .and_then(|row| row.split_once(" |"))
        else {
            continue;
        };
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let id = id.trim_start_matches('0');
        let id = format!("D-{}", if id.is_empty() { "0" } else { id });
        if !seen.insert(id.clone()) {
            rows.remove(&id);
            continue;
        }
        let (first, rest) = cells.split_once('|').unwrap_or((cells, ""));
        let statement = if rest.trim().is_empty() {
            first
        } else {
            rest.split('|').next().unwrap_or_default()
        };
        if let Some(row) = parse_row(statement) {
            rows.insert(id, row);
        }
    }
    Ok(rows)
}

/// Extract the canonical ruling, its scope and its binding from a decision cell.
fn parse_row(cell: &str) -> Option<GoRow> {
    let cell = cell.split_whitespace().collect::<Vec<_>>().join(" ");
    let (prefix, statement) = ruling(&cell);
    let statement = statement?;
    let (pr_project, pr) = pull_request(statement).map_or((None, None), |(project, pr)| {
        (project.map(str::to_owned), Some(pr))
    });
    Some(GoRow {
        statement: statement.to_owned(),
        prefix: prefix.map(str::to_owned),
        keys: key_scope(statement),
        pr,
        pr_project,
        head: full_head(statement),
    })
}

/// Absent GO-KEYS is legacy scope. A malformed or repeated block authorizes no keys.
/// Each key must end in an alphanumeric character, as required by the GO row gate.
fn key_scope(statement: &str) -> Option<Vec<String>> {
    static MARKER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|[^\w-])GO-KEYS\b").unwrap());
    static BLOCK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s+\[([^\]]*)\](?:$|[\s;])").unwrap());
    static KEY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\A[A-Za-z0-9_.-]+:[A-Za-z0-9_.-]*[A-Za-z0-9]\z").unwrap());
    let mut markers = MARKER.find_iter(statement);
    let marker = markers.next()?;
    if markers.next().is_some() {
        return Some(Vec::new());
    }
    let Some(block) = BLOCK.captures(&statement[marker.end()..]) else {
        return Some(Vec::new());
    };
    let keys = block[1].split(',').map(str::trim);
    if keys.clone().all(|key| KEY.is_match(key)) {
        return Some(keys.map(str::to_owned).collect());
    }
    Some(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::rows;

    #[test]
    fn round_two_indexes_compact_and_project_decision_rows() {
        let result = rows("| D-42 | GO #12 |\n| D-43 | project | GO #13 | OPERATOR |\n").unwrap();
        assert_eq!(result.get("D-42").and_then(|row| row.pr), Some(12));
        assert_eq!(result.get("D-43").and_then(|row| row.pr), Some(13));
    }

    /// An unmatched fence opener refuses the document before any row is usable.
    #[test]
    fn go_document_refuses_an_unclosed_backtick_fence_with_a_supersession() {
        let log = "| D-1 | demo | GO #13 | OPERATOR |\n\
                   ```text\n\
                   | D-2 | demo | Supersedes: D-1 |\n";
        assert_eq!(
            rows(log).err().as_deref(),
            Some("unclosed code fence in decision log at line 2")
        );
    }

    /// Legacy line delimiters must be applied before checking fence visibility.
    #[test]
    fn go_document_excludes_fenced_rows_after_legacy_separators() {
        for separator in ["\u{2028}", "\r", "\r\n"] {
            let text = [
                "Example",
                "~~~",
                "| D-42 | demo | GO #12 |",
                "~~~",
                "```inline``` is prose",
                "| D-43 | demo | GO #13 |",
            ]
            .join(separator);
            assert_eq!(rows(&text).unwrap().keys().collect::<Vec<_>>(), ["D-43"]);
        }
    }

    /// Git insertion follows the first physical table boundary and requires it to be prose.
    #[test]
    fn row_insertion_checks_the_physical_boundary_after_legacy_separators() {
        use crate::land::finish_row::insert_row;
        let row = "| D-43 | demo | GO #13 |";
        let preface = "Decisions\u{2028}history\n";
        let table = "| id | project | decision |\n|---|---|---|\n";
        let log = format!("{preface}{table}");
        assert_eq!(insert_row(&log, row).unwrap(), format!("{log}{row}\n"));
        let crlf = log.replace('\n', "\r\n");
        assert_eq!(insert_row(&crlf, row).unwrap(), format!("{crlf}{row}\n"));
        let fenced = format!("{preface}~~~\n{table}~~~\n{table}");
        assert!(insert_row(&fenced, row).is_err());
    }

    #[test]
    fn round_two_fences_require_the_opening_marker_and_length() {
        let result = rows(concat!(
            "````markdown\n```\n| D-21 | project | GO #21 |\n",
            "~~~\n| D-22 | project | GO #22 |\n",
            "```` trailing text\n| D-23 | project | GO #23 |\n",
            "````\n| D-24 | project | GO #24 |\n",
        ))
        .unwrap();
        assert_eq!(result.keys().collect::<Vec<_>>(), ["D-24"]);
    }

    /// Broken source diagnostics win over a partial index, including for a GO above the fence.
    #[test]
    fn go_document_refuses_unclosed_fences() {
        for (opening, log) in
            crate::decision_ledger::open_fence_positions("| D-10 | demo | GO #10 |")
        {
            assert_eq!(
                rows(&log).err().as_deref(),
                Some(format!("unclosed code fence in decision log at line {opening}").as_str())
            );
        }
    }
}
