//! Check ledger row shape and authority before allocating its decision ID.
use super::store::{self, document, head, select};
use super::{refused, visible, Object, Python, Result};
use crate::{
    decision_ledger::digest,
    keeper_policy::claim_activity::{hold_fields, seconds},
    land::{decision_go_statement, finish_row, go_statement},
};
use regex::Regex;
use serde::Deserialize;
use serde_json::json;
use std::sync::LazyLock;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Row {
    pub project: String,
    by: String,
    text: String,
    why: String,
    kind: String,
}

impl Row {
    /// Apply the same cell constraints as the Git decision recorder.
    fn validate(&self) -> std::result::Result<(), String> {
        for (label, field) in [
            ("project", &self.project),
            ("by", &self.by),
            ("why", &self.why),
            ("text", &self.text),
        ] {
            crate::decision_record::one_line(label, field, self.kind == "go" && label == "text")?;
        }
        let mut names = super::names(&self.project).peekable();
        if names.peek().is_none()
            || names.any(|name| {
                name.len() > 64
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
        {
            return Err("invalid decision project cell".into());
        }
        if self.by.trim().is_empty() || self.text.trim().is_empty() {
            return Err("by and text must not be empty".into());
        }
        match self.kind.as_str() {
            "decision" if decision_go_statement(self.text.trim()).is_some() => {
                Err("a decision cannot carry a GO statement".into())
            }
            "decision" | "go" => Ok(()),
            _ => Err("kind must be decision or go".into()),
        }
    }
}

/// Check item effects and retirement targets against the principal's projects.
fn scoped_effects(
    py: &Python,
    conn: &Object<'_>,
    row: &Row,
    projects: &[String],
    log: &str,
    hold_key: Option<&str>,
) -> Result<bool> {
    static OPERATOR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:source\s*:\s*operator\b|waiver\s*:|waives\s*:|waives-seats\s*:)")
            .unwrap()
    });
    static CLOSE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\bCLOSE ([A-Za-z0-9_.-]+:[A-Za-z0-9_.-]+)").unwrap());
    let runs = py.module("plangraph.keeper.store_runs")?;
    if operator_by(py, &runs, &row.by)?
        || OPERATOR.is_match(&row.text)
        || OPERATOR.is_match(&row.why)
    {
        return Ok(false);
    }
    let adapter = py.module("plangraph.keeper.evidence_decisions")?;
    let cell = py.text(&row.text)?;
    let pattern = adapter.attr("_CLOSES_RE")?;
    let mut keys: Vec<String> = adapter
        .method("close_commit_scope", &[&cell])?
        .method("keys", &[])
        .and_then(|keys| py.module("builtins")?.method("list", &[&keys]))?
        .decode_json()?;
    if pattern.method("search", &[&cell])?.truth()? && keys.is_empty() {
        return Ok(false);
    }
    let supersedes = adapter.method(
        "_listed_tokens",
        &[&cell, &adapter.attr("_SUPERSEDES_ITEMS_RE")?],
    )?;
    let supersedes: Vec<String> = py
        .module("builtins")?
        .method("list", &[&supersedes])?
        .decode_json()?;
    keys.extend(supersedes);
    keys.extend(hold_key.map(str::to_owned));
    for text in [&row.text, &row.by, &row.why] {
        keys.extend(
            CLOSE
                .captures_iter(text)
                .map(|found| found[1].trim_end_matches('.').into()),
        );
    }
    if row.kind == "go" {
        let Some(statement) = decision_go_statement(row.text.trim()) else {
            return Ok(false);
        };
        let Some((repository, _)) = go_statement::pull_request(statement) else {
            return Ok(false);
        };
        if repository.is_some_and(|repo| !projects.iter().any(|project| project == repo)) {
            return Ok(false);
        }
        let scope = runs.method("go_key_scope", &[&py.text(statement)?])?;
        if !scope.truth()? {
            return Ok(false);
        }
        let scope: Vec<String> = py
            .module("builtins")?
            .method("list", &[&scope])?
            .decode_json()?;
        keys.extend(scope);
    }
    for key in keys {
        let item_project: Option<String> = select(
            py,
            conn,
            "SELECT COALESCE((SELECT to_json(project)::text FROM items WHERE key=?),'null')",
            &[&py.text(&key)?],
        )?;
        if !item_project.is_some_and(|p| projects.contains(&p)) {
            return Ok(false);
        }
    }
    let mut retirements = crate::decision_ledger::retirement_targets(&row.text).peekable();
    if retirements.peek().is_some() {
        let rows: std::collections::BTreeMap<String, Vec<String>> = adapter
            .method("parse_rows", &[&py.text(log)?])?
            .decode_json()?;
        let reader =
            adapter.method("DecisionsAdapter", &[&py.module("builtins")?.attr("None")?])?;
        return py.with(&reader.method("snapshot", &[])?, |_| {
            reader
                .attr("_local")?
                .attr("snapshot")?
                .method("__setitem__", &[&py.text("text")?, &py.text(log)?])?;
            for retired in retirements {
                let id = format!("D-{}", store::canonical(retired));
                let Some([line]) = rows.get(&id).map(Vec::as_slice) else {
                    return Ok(false);
                };
                if !crate::decision_ledger::row_cells(line)
                    .is_some_and(|(_, project)| visible(project, projects))
                {
                    return Ok(false);
                }
                let fields: std::collections::BTreeMap<String, String> =
                    reader.method("fields", &[&py.text(&id)?])?.decode_json()?;
                let Some(by) = fields.get("by") else {
                    return Ok(false);
                };
                if operator_by(py, &runs, by)?
                    || OPERATOR.is_match(fields.get("decision").map_or("", String::as_str))
                    || OPERATOR.is_match(fields.get("why").map_or("", String::as_str))
                {
                    return Ok(false);
                }
            }
            Ok(true)
        });
    }
    Ok(true)
}

/// Use the existing decision authority test for both new and retired authors.
fn operator_by(py: &Python, runs: &Object<'_>, by: &str) -> Result<bool> {
    runs.method("_operator_authority", &[&py.json(&json!({"by":by}))?])?
        .truth()
}

/// Validate and append in the same transaction that selected the next ID.
pub(super) fn append<'py>(
    py: &'py Python,
    conn: &Object<'py>,
    row: Row,
    actor: &str,
    router: bool,
    projects: &[String],
) -> Result<Option<Object<'py>>> {
    if let Err(reason) = row.validate() {
        return refused(py, "validation", &reason);
    }
    let hold_key = if let Some(mut fields) = hold_fields(&row.text) {
        let invalid = "invalid claim hold: expected HOLD idle-claim KEY EPOCH EXPIRY";
        let (Some(key), Some(epoch), Some(expiry), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return refused(py, "validation", invalid);
        };
        if epoch.parse::<i64>().is_err()
            || seconds(expiry).is_none()
            || !py
                .module("plangraph.keeper.context_sources")?
                .attr("_KEY_RE")?
                .method("fullmatch", &[&py.text(key)?])?
                .truth()?
        {
            return refused(py, "validation", invalid);
        }
        Some(key)
    } else {
        None
    };
    if row.kind == "go" {
        let (accepted, reason): (bool, String) = py
            .module("plangraph.keeper.store_runs")?
            .method("go_row_check", &[&py.text(row.text.trim())?])?
            .decode_json()?;
        if !accepted {
            return refused(py, "validation", &reason);
        }
    }
    let [project, by, text, why, kind] = [
        row.project.as_str(),
        row.by.as_str(),
        row.text.as_str(),
        row.why.as_str(),
        row.kind.as_str(),
    ]
    .map(str::trim);
    let identity = if kind == "go" {
        go_statement::publication_cell(text)
    } else {
        text
    };
    let hash = digest([project, by, identity, why, kind].join("\n").as_bytes());
    let position = head(py, conn)?;
    let log = document(py, conn, &position)?;
    if !router && !scoped_effects(py, conn, &row, projects, &log, hold_key)? {
        return refused(
            py,
            "forbidden",
            "only router may record operator or foreign-project authority",
        );
    }
    let existing: Option<(i64, i64)> = select(
        py,
        conn,
        "SELECT COALESCE(
        (SELECT json_build_array(id,seq)::text FROM decision_rows WHERE request_sha256=?),'null')",
        &[&py.text(&hash)?],
    )?;
    let (id, seq) = if let Some(row) = existing {
        row
    } else {
        if kind == "go" && finished_go_exists(&log, project, text) {
            return refused(
                py,
                "conflict",
                "a different finished GO is already recorded for this train head",
            );
        }
        if position.import_id.is_none() || !prose_table(py, &log)? {
            return refused(
                py,
                "conflict",
                "import a decision log with a complete table header first",
            );
        }
        let floor: i64 = select(
            py,
            conn,
            "SELECT COALESCE(MAX(next_id),1)::text FROM decision_imports",
            &[],
        )?;
        let highest: i64 = select(
            py,
            conn,
            "SELECT COALESCE(MAX(id),0)::text FROM decision_rows",
            &[],
        )?;
        let Some(next) = highest.checked_add(1) else {
            return refused(py, "conflict", "decision id space exhausted");
        };
        let id = next.max(floor);
        let line = finish_row::table_row(id as u64, project, &format!("{text} | {by} | {why}"));
        let seq = store::insert(
            py,
            conn,
            store::NewRow {
                id: Some(id),
                project,
                line: &line,
                kind,
                digest: Some(&hash),
            },
            actor,
        )?;
        (id, seq)
    };
    py.json(&json!({"id":id,"seq":seq})).map(Some)
}

/// Check for an active finished GO with the same train binding.
fn finished_go_exists(log: &str, project: &str, text: &str) -> bool {
    let binding = |cell: &str| {
        let statement = go_statement::statement(cell)?;
        if !statement.starts_with("GO #") || !statement.contains(" merged as ") {
            return None;
        }
        go_statement::binding(statement, project)
    };
    let Some(wanted) = binding(text) else {
        return false;
    };
    let retired = crate::decision_ledger::retired_ids(log);
    let mut active = crate::decision_ledger::active_lines(log, &retired);
    active.any(|line| {
        crate::decision_ledger::row_cells(line).is_some_and(|(_, scope)| scope == project)
            && line
                .split('|')
                .nth(3)
                .map(str::trim)
                .and_then(binding)
                .is_some_and(|found| found == wanted)
    })
}

/// The first separator must place an appended row where the frozen readers can see it.
fn prose_table(py: &Python, log: &str) -> Result<bool> {
    let mut prefix = String::new();
    for line in log.split_inclusive('\n') {
        prefix.push_str(line);
        if let Some(separator) = line
            .strip_suffix('\n')
            .filter(|line| line.starts_with("|---"))
        {
            return Ok(super::prose(py, &prefix)?
                .last()
                .is_some_and(|line| line == separator));
        }
    }
    Ok(false)
}
