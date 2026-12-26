//! Decision ledger storage and document assembly on the caller's transaction.
use super::super::{Object, Python, Result};
use crate::decision_ledger::row_cells;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// One appended row.
#[derive(Deserialize, Serialize)]
pub(super) struct Entry {
    pub seq: i64,
    pub line: String,
}

/// A decision prepared for insertion, with provenance and optional retry identity.
pub(super) struct NewRow<'a> {
    pub id: Option<i64>,
    pub project: &'a str,
    pub line: &'a str,
    pub kind: &'a str,
    pub digest: Option<&'a str>,
}

/// The import and append positions of one committed document.
#[derive(Deserialize)]
pub(in crate::keeper_policy::refresh_preview) struct Head {
    pub import_id: Option<i64>,
    pub seq: i64,
}

/// Select a JSON scalar using parameters bound by the Keeper's Postgres adapter.
pub(in crate::keeper_policy::refresh_preview) fn select<T: DeserializeOwned>(
    py: &Python,
    conn: &Object<'_>,
    sql: &str,
    params: &[&Object<'_>],
) -> Result<T> {
    let row = execute(py, conn, sql, params)?.method("fetchone", &[])?;
    let data = row.method("__getitem__", &[&py.int(0)?])?;
    serde_json::from_str(&py.decode(&data)?)
        .map_err(|e| format!("invalid decision ledger projection: {e}"))
}

/// Execute a parameterized statement on the current transaction.
pub(super) fn execute<'py>(
    py: &'py Python,
    conn: &Object<'py>,
    sql: &str,
    params: &[&Object<'py>],
) -> Result<Object<'py>> {
    conn.method("execute", &[&py.text(sql)?, &py.arguments(params)?])
}

/// Determine whether a database has the ledger migration.
pub(in crate::keeper_policy::refresh_preview) fn installed(
    py: &Python,
    conn: &Object<'_>,
) -> Result<bool> {
    select(
        py,
        conn,
        "SELECT (to_regclass('decision_rows') IS NOT NULL
        AND to_regclass('decision_imports') IS NOT NULL
        AND to_regclass('decision_import_lines') IS NOT NULL
        AND to_regclass('decision_import_parts') IS NOT NULL)::text",
        &[],
    )
}

/// Read the positions using the two primary-key indexes.
pub(in crate::keeper_policy::refresh_preview) fn head(
    py: &Python,
    conn: &Object<'_>,
) -> Result<Head> {
    select(
        py,
        conn,
        "SELECT jsonb_build_object('import_id',(SELECT MAX(id) FROM decision_imports),
        'seq',COALESCE((SELECT MAX(seq) FROM decision_rows),0))::text",
        &[],
    )
}

/// Build the document at an exact immutable position. Import lines retain their delimiters.
pub(in crate::keeper_policy::refresh_preview) fn document(
    py: &Python,
    conn: &Object<'_>,
    at: &Head,
) -> Result<String> {
    let sql = "WITH base AS (
        SELECT line_no,line FROM decision_import_lines WHERE import_id=?
    ), boundary AS (
        SELECT COALESCE(MIN(line_no) FILTER (WHERE left(line,4)='|---'),MAX(line_no),0) AS line_no FROM base
    )
    SELECT to_json(
        COALESCE((SELECT string_agg(line,'' ORDER BY b.line_no) FROM base b,boundary a WHERE b.line_no<=a.line_no),'')
        || COALESCE((SELECT string_agg(line || E'\\n','' ORDER BY seq DESC) FROM decision_rows WHERE seq<=?),'')
        || COALESCE((SELECT string_agg(line,'' ORDER BY b.line_no) FROM base b,boundary a WHERE b.line_no>a.line_no),'')
    )::text";
    select(
        py,
        conn,
        sql,
        &[&py.int(at.import_id.unwrap_or(0))?, &py.int(at.seq)?],
    )
}

/// Return the ordered append-only changes following a bookmark.
pub(super) fn since(py: &Python, conn: &Object<'_>, first: i64, last: i64) -> Result<Vec<Entry>> {
    select(
        py,
        conn,
        "SELECT COALESCE(json_agg(d ORDER BY seq),'[]')::text
        FROM (SELECT seq,line FROM decision_rows WHERE seq>? AND seq<=?) d",
        &[&py.int(first)?, &py.int(last)?],
    )
}

/// Index legacy row spellings by the id normalized by evidence readers.
pub(super) fn indexed(log: &str) -> BTreeMap<String, Vec<&str>> {
    let mut rows = BTreeMap::<_, Vec<_>>::new();
    for line in log.split_inclusive('\n') {
        if let Some((id, _)) = row_cells(line) {
            rows.entry(canonical(id))
                .or_default()
                .push(line.strip_suffix('\n').unwrap_or(line));
        }
    }
    rows
}

/// Canonical spelling of a historical id, including ids with a letter suffix.
pub(super) fn canonical(id: &str) -> String {
    let bare = id.trim_start_matches('0');
    if bare.is_empty() {
        "0".into()
    } else {
        bare.into()
    }
}

/// Report absent or changed rows, accounting for repeated lines.
pub(in crate::keeper_policy::refresh_preview) fn missing(
    expected: &str,
    candidate: &str,
) -> Vec<String> {
    let candidate = indexed(candidate);
    indexed(expected)
        .into_iter()
        .filter_map(|(id, mut lines)| {
            lines.sort_unstable();
            if let Some(found) = candidate.get(&id) {
                for line in found {
                    if let Ok(index) = lines.binary_search(line) {
                        lines.remove(index);
                    }
                }
            }
            (!lines.is_empty()).then(|| format!("D-{id}"))
        })
        .collect()
}

/// Preserve existing rows and carry new ones bottom to top so their sequence follows the log.
pub(super) fn carry_plan<'a>(
    before: &str,
    log: &'a str,
    native: &[Entry],
) -> std::result::Result<(Vec<&'a str>, Vec<NewRow<'a>>), String> {
    if native.is_empty() {
        return Ok((log.split_inclusive('\n').collect(), Vec::new()));
    }
    let missing = missing(before, log);
    if !missing.is_empty() {
        return Err(format!(
            "decision import conflicts with {}",
            missing.join(", ")
        ));
    }
    let existing = indexed(before);
    for (id, lines) in indexed(log) {
        if existing.get(&id).is_some_and(|previous| lines != *previous) {
            return Err(format!("decision import conflicts with D-{id}"));
        }
    }
    let native: BTreeSet<_> = native
        .iter()
        .filter_map(|entry| row_cells(&entry.line).map(|(id, _)| canonical(id)))
        .collect();
    let mut base = Vec::new();
    let mut carried = Vec::new();
    for line in log.split_inclusive('\n') {
        let Some((id, project)) = row_cells(line) else {
            base.push(line);
            continue;
        };
        let key = canonical(id);
        if native.contains(&key) {
            continue;
        }
        if existing.contains_key(&key) {
            base.push(line);
        } else {
            let id = if id.bytes().all(|byte| byte.is_ascii_digit()) {
                Some(
                    id.parse::<i64>()
                        .map_err(|_| format!("archived row D-{id} exceeds the numeric range"))?,
                )
            } else {
                None
            };
            carried.push(NewRow {
                id,
                project,
                line: line.strip_suffix('\n').unwrap_or(line),
                kind: "carried",
                digest: None,
            });
        }
    }
    carried.reverse();
    Ok((base, carried))
}

/// Insert a native row or a carried historical row into the current write transaction.
pub(super) fn insert(py: &Python, conn: &Object<'_>, row: NewRow<'_>, actor: &str) -> Result<i64> {
    let none = py.module("builtins")?.attr("None")?;
    let id = match row.id {
        Some(id) => py.int(id)?,
        None => none.owned(),
    };
    let digest = match row.digest {
        Some(digest) => py.text(digest)?,
        None => none,
    };
    select(
        py,
        conn,
        "INSERT INTO decision_rows (id,project,line,kind,request_sha256,recorded_by)
        VALUES (?,?,?,?,?,?) RETURNING to_json(seq)::text",
        &[
            &id,
            &py.text(row.project)?,
            &py.text(row.line)?,
            &py.text(row.kind)?,
            &digest,
            &py.text(actor)?,
        ],
    )
}
