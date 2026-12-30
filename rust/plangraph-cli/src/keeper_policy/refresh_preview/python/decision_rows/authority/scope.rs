//! Resolve the items and decisions named by scoped authority fields.
use super::super::{
    store::{self, select},
    visible, Object, Python, Result,
};
use super::{privileged_by, router_effect, Row};
use crate::{decision_ledger::DecisionLog, land::go_statement};
use std::collections::{BTreeMap, BTreeSet};

/// Require each named item to exist in a project this writer serves.
pub(super) fn items_are_local(
    py: &Python,
    conn: &Object<'_>,
    projects: &[String],
    keys: Vec<String>,
) -> Result<bool> {
    for key in keys {
        let project: Option<String> = select(
            py,
            conn,
            "SELECT COALESCE((SELECT to_json(project)::text FROM items WHERE key=?),'null')",
            &[&py.text(&key)?],
        )?;
        if !project.is_some_and(|name| projects.contains(&name)) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Restrict an L1's GO to its repository and explicitly named local items.
pub(super) fn local_go(
    py: &Python,
    conn: &Object<'_>,
    runs: &Object<'_>,
    row: &Row,
    projects: &[String],
) -> Result<bool> {
    let Some(statement) = row.statement() else {
        return Ok(false);
    };
    let Some((repository, _)) = go_statement::pull_request(&statement) else {
        return Ok(false);
    };
    if repository.is_some_and(|repo| !projects.iter().any(|project| project == repo)) {
        return Ok(false);
    }
    let scope = runs.method("go_key_scope", &[&py.text(&statement)?])?;
    if !scope.truth()? {
        return Ok(false);
    }
    let scope = py
        .module("builtins")?
        .method("list", &[&scope])?
        .decode_json()?;
    items_are_local(py, conn, projects, scope)
}

/// Protect foreign decisions and rows whose authorship or text carries router authority.
pub(super) fn local_retirements(
    py: &Python,
    conn: &Object<'_>,
    adapter: &Object<'_>,
    row: &Row,
    projects: &[String],
    log: &DecisionLog<'_>,
) -> Result<bool> {
    let python_targets: Vec<String> = adapter
        .attr("_SUPERSEDES_RE")?
        .method("findall", &[&py.text(&row.text)?])?
        .decode_json()?;
    let targets: BTreeSet<_> = crate::decision_ledger::retirement_targets(&row.text)
        .chain(python_targets.iter().map(String::as_str))
        .map(|target| target.trim_start_matches('0'))
        .collect();
    if targets.is_empty() {
        return Ok(true);
    }
    let builtins = py.module("builtins")?;
    // Require the historical parser to recognize the same unique row before authorizing retirement.
    let legacy: BTreeMap<String, Vec<String>> = adapter
        .method("parse_rows", &[&py.text(log.raw())?])?
        .decode_json()?;
    let log = py.text(&log.prose())?;
    let rows: BTreeMap<String, Vec<String>> =
        adapter.method("parse_rows", &[&log])?.decode_json()?;
    let reader = adapter.method("DecisionsAdapter", &[&builtins.attr("None")?])?;
    let runs = py.module("plangraph.keeper.store_runs")?;
    py.with(&reader.method("snapshot", &[])?, |_| {
        reader
            .attr("_local")?
            .attr("snapshot")?
            .method("__setitem__", &[&py.text("text")?, &log])?;
        for target in targets {
            let target = if target.is_empty() { "0" } else { target };
            if target.chars().count() > 4300 {
                return Ok(false);
            }
            // Python's historical matcher also accepts Unicode decimal digits.
            let id = adapter.method("_did_num", &[&py.text(&format!("D-{target}"))?])?;
            let Ok(number) = id.decode_json::<i64>() else {
                return Ok(false);
            };
            let id = format!("D-{number}");
            let Some([line]) = rows.get(&id).map(Vec::as_slice) else {
                return Ok(false);
            };
            if legacy.get(&id).map(Vec::as_slice) != Some(std::slice::from_ref(line))
                || !crate::decision_ledger::row_cells(line)
                    .is_some_and(|(_, project)| visible(project, projects))
                || store::provenance(py, conn, number, line)?.is_some_and(|(_, router)| router)
            {
                return Ok(false);
            }
            let fields: BTreeMap<String, String> =
                reader.method("fields", &[&py.text(&id)?])?.decode_json()?;
            let Some(by) = fields.get("by") else {
                return Ok(false);
            };
            let cell = |name| fields.get(name).map_or("", String::as_str);
            // Old imported prose can already resemble a header. The fixed-position
            // readers still recognize its physical author and decision fields.
            let mut physical = line.split('|').skip(3).map(str::trim);
            let [text, author, why] = std::array::from_fn(|_| physical.next().unwrap_or_default());
            if privileged_by(py, &runs, by)?
                || privileged_by(py, &runs, author)?
                || router_effect(py, adapter, [cell("decision"), by, cell("why")])?.is_some()
                || router_effect(py, adapter, [text, author, why])?.is_some()
            {
                return Ok(false);
            }
        }
        Ok(true)
    })
}

/// Qualified keys bind exactly. A bare key can name an item in the writer's own scope.
pub(super) fn foreign_premise(
    py: &Python,
    conn: &Object<'_>,
    tokens: &[String],
    projects: &[String],
) -> Result<bool> {
    let tokens: Vec<_> = tokens
        .iter()
        .map(|token| token.trim_matches(['.', ':']))
        .filter(|token| token.contains(':') || (token.len() >= 6 && token.contains('-')))
        .collect();
    if tokens.is_empty() {
        return Ok(false);
    }
    select(
        py,
        conn,
        "WITH tokens AS (SELECT value FROM json_array_elements_text(?::json)),
              scope AS (SELECT value FROM json_array_elements_text(?::json))
         SELECT EXISTS(SELECT 1 FROM tokens t JOIN items i
         ON i.key=t.value OR (position(':' in t.value)=0 AND split_part(i.key,':',2)=t.value)
         WHERE i.project NOT IN (SELECT value FROM scope)
         AND NOT EXISTS (
             SELECT 1 FROM items own JOIN scope s ON own.project=s.value
             WHERE position(':' in t.value)=0 AND split_part(own.key,':',2)=t.value
         ))::text",
        &[
            &py.text(&serde_json::to_string(&tokens).map_err(|e| e.to_string())?)?,
            &py.text(&serde_json::to_string(projects).map_err(|e| e.to_string())?)?,
        ],
    )
}
