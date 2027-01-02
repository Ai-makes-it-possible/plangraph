//! Decision ledger storage and document assembly on the caller's transaction.
use super::super::{Object, Python, Result};
use super::keeper;
use crate::decision_ledger::{physical_body, row_cells, DecisionLog};
use pg_worker_core::review_split::decision_segments;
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
#[derive(Clone, Deserialize, PartialEq, Eq)]
pub(in crate::keeper_policy::refresh_preview) struct Head {
    pub import_id: Option<i64>,
    pub seq: i64,
}

/// Immutable bounds and identity of a verified import.
#[derive(Deserialize)]
pub(in crate::keeper_policy::refresh_preview) struct ImportReceipt {
    pub commit_sha: String,
    pub blob_sha256: String,
    pub next_id: i64,
    pub highest_seq: i64,
    pub base_id: i64,
}

/// Read the receipt for the pinned document head, including its full base.
pub(in crate::keeper_policy::refresh_preview) fn import_receipt(
    py: &Python,
    conn: &Object<'_>,
    id: i64,
) -> Result<ImportReceipt> {
    select(
        py,
        conn,
        "SELECT json_build_object('commit_sha',commit_sha,'blob_sha256',blob_sha256,
         'next_id',next_id,'highest_seq',highest_seq,'base_id',COALESCE(base_import_id,id))::text
         FROM decision_imports WHERE id=?",
        &[&py.int(id)?],
    )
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

/// Restore the Keeper's session-loss response after a SQL projection failed in Rust.
pub(in crate::keeper_policy::refresh_preview::python) fn recover_loss<'py>(
    py: &'py Python,
    conn: &Object<'py>,
    result: Result<Option<Object<'py>>>,
) -> Result<Option<Object<'py>>> {
    if result.is_err() && conn.attr_or_none("_lost")?.truth()? {
        let kind = py
            .module("plangraph.keeper.errors")?
            .attr("ConnectionLost")?;
        let error = kind.call(&[&py.text("statement")?], &[])?;
        unsafe { (py.0.set_exception)(kind.value, error.value) };
        return Ok(None);
    }
    result
}

/// Revalidate authentication under the writer lock, and audit a refusal after rollback.
pub(super) fn transaction<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    action: &str,
    work: impl FnOnce(&Object<'py>) -> Result<Option<Object<'py>>>,
) -> Result<Option<Object<'py>>> {
    let conn = store.attr("conn")?;
    let manager = store.method("_write", &[])?;
    let exit = manager.attr("__exit__")?;
    let builtins = py.module("builtins")?;
    let none = builtins.attr("None")?;
    let abort = builtins.attr("RuntimeError")?;
    let commit = py.arguments(&[&none, &none, &none])?;
    let rollback = py.arguments(&[&abort, &abort.call(&[], &[])?, &none])?;
    if keeper(&manager, "__enter__", &[])?.is_none() {
        return Ok(None);
    }
    let result = keeper(store, "_check_principal", &[principal]).and_then(|identity| {
        if identity.is_some() {
            work(&conn)
        } else {
            Ok(None)
        }
    });
    match recover_loss(py, &conn, result) {
        Ok(Some(reply)) => Ok(exit
            .forward_preserving_error(&commit, || Ok(()))?
            .map(|_| reply)),
        Ok(None) => {
            py.unwind_error(&exit, &rollback)?;
            audit_refusal(py, store, principal, action)
        }
        Err(error) => {
            py.rollback(&exit, &rollback);
            Err(error)
        }
    }
}

/// Keep the original refusal in flight while the existing audit sink records its code.
fn audit_refusal<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    action: &str,
) -> Result<Option<Object<'py>>> {
    let (kind, error, _) = py.take_exception()?;
    let refused = py.module("plangraph.keeper.errors")?.attr("Refused")?;
    let builtins = py.module("builtins")?;
    if builtins
        .method("isinstance", &[&error, &refused])?
        .truth()?
    {
        let result = (|| {
            store.method(
                "_audit",
                &[
                    principal,
                    &py.text(action)?,
                    &builtins.attr("None")?,
                    &builtins.attr("False")?,
                    &error.attr("code")?,
                    &error.attr("msg")?,
                ],
            )
        })();
        if result.is_err() {
            let conn = store.attr("conn")?;
            recover_loss(py, &conn, result.map(Some))?;
            return Ok(None);
        }
    }
    unsafe { (py.0.set_exception)(kind.value, error.value) };
    Ok(None)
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

/// Resolve the authenticated role of a native row, retaining protected import provenance.
pub(in crate::keeper_policy::refresh_preview) fn provenance(
    py: &Python,
    conn: &Object<'_>,
    id: i64,
    line: &str,
) -> Result<Option<(String, bool)>> {
    select(
        py,
        conn,
        "SELECT COALESCE((SELECT json_build_array(d.kind,COALESCE(p.role='router',false))::text
        FROM decision_rows d LEFT JOIN principals p ON p.name=d.recorded_by
        WHERE d.id=? AND d.line=?),'null')",
        &[&py.int(id)?, &py.text(line)?],
    )
}

/// Resolve a retry together with its authenticated author role.
pub(super) fn receipt(
    py: &Python,
    conn: &Object<'_>,
    hash: &str,
) -> Result<Option<(i64, i64, bool)>> {
    select(
        py,
        conn,
        "SELECT COALESCE((SELECT json_build_array(d.id,d.seq,COALESCE(p.role='router',false))::text
        FROM decision_rows d LEFT JOIN principals p ON p.name=d.recorded_by
        WHERE d.request_sha256=?),'null')",
        &[&py.text(hash)?],
    )
}

/// Build the document at an exact immutable position. Import lines retain their delimiters.
pub(in crate::keeper_policy::refresh_preview) fn document(
    py: &Python,
    conn: &Object<'_>,
    at: &Head,
) -> Result<String> {
    document_with_boundary(py, conn, at).map(|(document, _)| document)
}

/// Return the immutable document and byte offset of the sequence-ordered append block.
pub(super) fn document_with_boundary(
    py: &Python,
    conn: &Object<'_>,
    at: &Head,
) -> Result<(String, usize)> {
    let sql = "WITH base AS (
        SELECT line_no,line FROM decision_import_lines WHERE import_id=(
            SELECT COALESCE(base_import_id,id) FROM decision_imports WHERE id=?)
    ), boundary AS (
        SELECT COALESCE(MIN(line_no) FILTER (WHERE left(line,4)='|---'),MAX(line_no),0) AS line_no FROM base
    ), front AS (
        SELECT COALESCE(string_agg(line,'' ORDER BY b.line_no),'') AS prefix
        FROM base b,boundary a WHERE b.line_no<=a.line_no
    )
    SELECT json_build_array(
        prefix
        || COALESCE((SELECT string_agg(line || E'\\n','' ORDER BY seq DESC) FROM decision_rows WHERE seq<=?),'')
        || COALESCE((SELECT string_agg(line,'' ORDER BY b.line_no) FROM base b,boundary a WHERE b.line_no>a.line_no),''),
        octet_length(prefix)
    )::text FROM front";
    select(
        py,
        conn,
        sql,
        &[&py.int(at.import_id.unwrap_or(0))?, &py.int(at.seq)?],
    )
}

/// Associate hidden occurrences with their stored sequence at the exact render offset.
pub(super) fn hidden_appends(
    log: &DecisionLog<'_>,
    mut at: usize,
    rows: &[Entry],
) -> BTreeSet<i64> {
    let mut physical = log
        .shared_physical_lines()
        .scan(0, |offset, (line, visible)| {
            let start = *offset;
            *offset += line.len();
            Some((start, line, visible))
        })
        .peekable();
    let mut hidden = BTreeSet::new();
    for row in rows.iter().rev() {
        while physical.peek().is_some_and(|(start, _, _)| *start < at) {
            physical.next();
        }
        if !physical.peek().is_some_and(|(start, line, visible)| {
            *visible && *start == at && line.strip_suffix('\n') == Some(row.line.as_str())
        }) {
            hidden.insert(row.seq);
        }
        at += row.line.len() + 1;
    }
    hidden
}

/// Require the physical insertion point to be in a visible decision table.
pub(super) fn append_table_headers<'a>(log: &DecisionLog<'a>) -> Option<[&'a str; 2]> {
    use pg_worker_core::review_split::{decision_segments, legacy_decision_prose};
    let mut header = "";
    let mut end = 0;
    for (raw, prose) in log.physical_lines() {
        end += raw.len();
        if raw.starts_with("|---") {
            let separator = (raw.ends_with('\n') && prose).then(|| physical_body(raw))?;
            let lines = decision_segments(&log.raw()[..end]).map(|(line, _)| line);
            let [historical_header, historical_separator] = legacy_decision_prose(lines)
                .fold([None, None], |[_, last], line| [last, Some(line)]);
            return historical_separator
                .is_some_and(|line| std::ptr::eq(line, separator))
                .then_some([header, historical_header?]);
        }
        let line = if prose { physical_body(raw) } else { "" };
        if !line.starts_with("    ") && !line.starts_with('\t') {
            header = line;
        }
    }
    None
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

/// Index physical occurrences, including examples and rows in an unclosed historical fence.
fn indexed(log: &str) -> BTreeMap<String, Vec<&str>> {
    let mut rows = BTreeMap::<_, Vec<_>>::new();
    for line in log.split_terminator('\n') {
        if let Some((id, _)) = row_cells(line) {
            rows.entry(canonical(id)).or_default().push(line);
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

/// Report expected rows whose exact lines or occurrence counts differ.
pub(in crate::keeper_policy::refresh_preview) fn missing(
    expected: &str,
    candidate: &str,
) -> Vec<String> {
    differing_ids(&indexed(expected), &indexed(candidate))
}

/// Compare exact bytes and multiplicity using already indexed documents.
fn differing_ids(
    expected: &BTreeMap<String, Vec<&str>>,
    candidate: &BTreeMap<String, Vec<&str>>,
) -> Vec<String> {
    expected
        .iter()
        .filter(|(id, lines)| candidate.get(*id) != Some(*lines))
        .map(|(id, _)| format!("D-{id}"))
        .collect()
}

/// Validate every existing row and prepare new rows in bottom-to-top log order.
pub(super) fn carried_rows<'a>(
    before: &str,
    log: &'a str,
) -> std::result::Result<Vec<NewRow<'a>>, String> {
    let visible = DecisionLog::parse(log)?;
    let existing = indexed(before);
    let physical = indexed(log);
    let missing = differing_ids(&existing, &physical);
    if !missing.is_empty() {
        return Err(format!(
            "decision import conflicts with {}",
            missing.join(", ")
        ));
    }
    let mut carried = Vec::new();
    let mut logical_counts = BTreeMap::new();
    for (line, _) in decision_segments(log) {
        if let Some((id, _)) = row_cells(line) {
            *logical_counts.entry(canonical(id)).or_insert(0) += 1;
        }
    }
    for line in visible.lines() {
        let Some((id, project)) = row_cells(line) else {
            continue;
        };
        let key = canonical(id);
        if existing.contains_key(&key) {
            continue;
        }
        let Some([stored]) = physical.get(&key).map(Vec::as_slice) else {
            return Err(format!("invalid or repeated carried row D-{id}"));
        };
        if key == "0" || logical_counts[&key] != 1 || !std::ptr::eq(stored.as_ptr(), line.as_ptr())
        {
            return Err(format!("invalid or repeated carried row D-{id}"));
        }
        let id = if id.bytes().all(|byte| byte.is_ascii_digit()) {
            let number = id
                .parse::<i64>()
                .map_err(|_| format!("archived row D-{id} exceeds the numeric range"))?;
            Some(number)
        } else {
            None
        };
        carried.push(NewRow {
            id,
            project,
            line: stored,
            kind: "carried",
            digest: None,
        });
    }
    carried.reverse();
    Ok(carried)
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

#[cfg(test)]
mod occurrence_tests {
    use super::*;

    /// Logical line boundaries cannot discard bytes or introduce another archived occurrence.
    #[test]
    fn carry_forward_keeps_a_complete_row_with_a_unicode_separator() {
        let row = "| D-42 | demo | First sentence.\u{2028}Second sentence. | operator | |";
        let input = format!("{row}\n");
        let carried = carried_rows("", &input).unwrap();
        assert_eq!((carried[0].id, carried[0].line), (Some(42), row));
        let duplicate = format!("{input}~~~\nexample\u{2028}| D-042 | demo | example |\n~~~\n");
        assert_eq!(
            carried_rows("", &duplicate).err().as_deref(),
            Some("invalid or repeated carried row D-42")
        );
        let fragment = "example\u{2028}| D-43 | demo | not a physical row |\n";
        assert!(carried_rows("", fragment).is_err());
    }

    /// The stored sequence refers to its own rendered occurrence, even if the bytes repeat.
    #[test]
    fn hidden_append_mapping_uses_the_exact_render_offset() {
        let row = "| D-42 | other | fixture | holder | why |";
        let entries = [Entry {
            seq: 1,
            line: row.into(),
        }];
        let prefix = "~~~\r\n```\r\n|---|---|---|---|---|\r\n";
        let text = format!("{prefix}{row}\n```\r\n~~~\r\n{row}\r\n");
        let log = DecisionLog::parse(&text).unwrap();
        assert_eq!(
            hidden_appends(&log, prefix.len(), &entries),
            BTreeSet::from([1])
        );
        let prefix = "|---|---|---|---|---|\n";
        let text = format!("{prefix}{row}\n~~~\n```\n{row}\n```\n~~~\n");
        let log = DecisionLog::parse(&text).unwrap();
        assert!(hidden_appends(&log, prefix.len(), &entries).is_empty());
    }

    /// A fenced occurrence reserves its ID even when the historical base cannot be parsed.
    #[test]
    fn physical_import_ids_include_quoted_and_unclosed_rows() {
        let old = "~~~\n| D-42 | demo | Old example. |\n";
        let repaired = format!("{old}~~~\n");
        assert!(carried_rows(old, &repaired).unwrap().is_empty());
        let reused = format!("| D-042 | demo | New decision. |\n{repaired}");
        assert_eq!(missing(old, &reused), ["D-42"]);
        assert_eq!(
            carried_rows(old, &reused).err().as_deref(),
            Some("decision import conflicts with D-42")
        );
    }
}
