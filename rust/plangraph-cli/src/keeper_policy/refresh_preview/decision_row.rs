//! One row of the protected decision log, read by the Keeper's decision reader: the log's origin
//! main is fetched, and a checkout never answers for it.

use super::installation;
use super::python::Result;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// What a row's cell opens with when the row itself says it no longer holds.
const RETIRED: [&str; 4] = ["withdrawn", "superseded", "replaced", "corrected"];

/// The decision cell of `id` as `{"cell":...}`, or `{"held":...}` naming why it decides nothing.
pub(crate) fn read(python: Option<PathBuf>, log: &Path, id: &str) -> Value {
    match row(python, log, id) {
        Ok(Ok(cell)) => json!({ "cell": cell }),
        Ok(Err(held)) => json!({ "held": held }),
        Err(error) => {
            eprintln!("decision log: {}", pg_worker_core::redact::redact(&error));
            json!({"held":"decision_unreadable"})
        }
    }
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
    // The strict read raises when the log cannot be fetched or read.
    let rows = adapter.method("_rows_strict", &[])?;
    let id: Option<String> = adapter
        .method("_canonical", &[&py.text(id)?])?
        .decode_json()?;
    let lines: BTreeMap<String, Vec<String>> = rows.decode_json()?;
    let retired: BTreeMap<String, String> =
        module.method("superseded_map", &[&rows])?.decode_json()?;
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
    if retired.contains_key(&id) || RETIRED.iter().any(|word| opening.starts_with(word)) {
        return Ok(Err("decision_withdrawn"));
    }
    Ok(Ok(cell))
}
