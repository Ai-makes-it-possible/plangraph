//! One row of the protected decision log, read by the Keeper's decision reader: the log's origin
//! main is fetched, and a checkout never answers for it.

use super::installation;
use super::python::Result;
use crate::decision_ledger::{is_retired, DecisionLog};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// What a row's cell opens with when the row itself says it no longer holds.
const RETIRED: [&str; 4] = ["withdrawn", "superseded", "replaced", "corrected"];

/// The decision cell of `id` as `{"cell":...}`, or `{"held":...}` naming why it decides nothing.
pub(crate) fn read(python: Option<PathBuf>, log: &Path, id: &str) -> Value {
    report(row(python, log, id), "decision log")
}

/// Read the one active row of `id`; the inner error names a row that decides nothing.
fn row(
    python: Option<PathBuf>,
    log: &Path,
    id: &str,
) -> Result<std::result::Result<String, &'static str>> {
    let py = installation::load(&installation::executable(python)?)?;
    let module = py.module("plangraph.keeper.evidence_decisions")?;
    let log = log.to_str().ok_or("decision log path is not UTF-8")?;
    let adapter = module
        .attr("DecisionsAdapter")?
        .call(&[&py.text(log)?], &[("from_origin", &py.int(1)?)])?;
    let text = adapter
        .attr("_read_document")?
        .call(&[], &[("_strict", &py.int(1)?)])?;
    check_row(&py, &text, id)
}

/// Evaluate the same grant semantics on text from the Keeper transport.
pub(crate) fn read_text(python: Option<PathBuf>, text: &str, id: &str) -> Value {
    let result = (|| {
        let py = installation::load(&installation::executable(python)?)?;
        let text = py.text(text)?;
        check_row(&py, &text, id)
    })();
    report(result, "Keeper decision document")
}

/// Report transport or parser faults separately from decisions that hold a start.
fn report(result: Result<std::result::Result<String, &'static str>>, source: &str) -> Value {
    match result {
        Ok(Ok(cell)) => json!({"cell":cell}),
        Ok(Err(held)) => json!({"held":held}),
        Err(error) => {
            eprintln!("{source}: {}", pg_worker_core::redact::redact(&error));
            json!({"held":"decision_unreadable"})
        }
    }
}

/// Parse one Keeper grant row and check it against the document's retirement list.
pub(in crate::keeper_policy::refresh_preview) fn check_row(
    py: &super::Python,
    text: &super::Object<'_>,
    id: &str,
) -> Result<std::result::Result<String, &'static str>> {
    let text = py.decode(text)?;
    let log = DecisionLog::parse(&text)?;
    let module = py.module("plangraph.keeper.evidence_decisions")?;
    let rows = module.method("parse_rows", &[&py.text(&log.prose())?])?;
    let id: Option<String> = module
        .attr("DecisionsAdapter")?
        .method("_canonical", &[&py.text(id)?])?
        .decode_json()?;
    let lines: BTreeMap<String, Vec<String>> = rows.decode_json()?;
    let Some((id, lines)) = id.and_then(|id| lines.get(&id).map(|found| (id, found))) else {
        return Ok(Err("decision_missing"));
    };
    let [line] = lines.as_slice() else {
        return Ok(Err("decision_ambiguous"));
    };
    let cell = py.decode(&module.method("_decision_cell", &[&py.text(line)?])?)?;
    let opening = cell
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .to_ascii_lowercase();
    if is_retired(&log.retired(), &id) || RETIRED.iter().any(|word| opening.starts_with(word)) {
        return Ok(Err("decision_withdrawn"));
    }
    Ok(Ok(cell))
}
