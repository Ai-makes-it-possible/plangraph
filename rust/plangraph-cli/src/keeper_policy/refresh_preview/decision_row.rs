//! One row of the protected decision log, read by the Keeper's decision reader: the log's origin
//! main is fetched, and a checkout never answers for it.

use super::installation;
use super::python::Result;
use crate::decision_ledger::{is_retired, self_retired, DecisionLog};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Compare the frozen parser on the original and validated projections of one pinned document.
pub(in crate::keeper_policy::refresh_preview) struct DecisionRowViews<'a> {
    historical: BTreeMap<String, Vec<String>>,
    validated: BTreeMap<String, Vec<String>>,
    shared: BTreeMap<String, Vec<&'a str>>,
}

impl<'a> DecisionRowViews<'a> {
    /// Delegate row syntax and canonical IDs to the existing evidence parser.
    pub(in crate::keeper_policy::refresh_preview) fn parse(
        py: &super::Python,
        module: &super::Object<'_>,
        log: &DecisionLog<'a>,
    ) -> Result<Self> {
        let parse = |text: &str| {
            module
                .method("parse_rows", &[&py.text(text)?])?
                .decode_json()
        };
        let mut shared = BTreeMap::<String, Vec<&str>>::new();
        for line in log.shared_lines() {
            if let Some((digits, _)) = line
                .strip_prefix("| D-")
                .and_then(|rest| rest.split_once(" |"))
            {
                if !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()) {
                    let normalized = digits.trim_start_matches('0');
                    let number = if normalized.is_empty() {
                        "0"
                    } else {
                        normalized
                    };
                    shared.entry(format!("D-{number}")).or_default().push(line);
                }
            }
        }
        Ok(Self {
            historical: parse(log.raw())?,
            validated: parse(&log.adapter_prose())?,
            shared,
        })
    }

    /// Preserve all retirement spellings supported by the original Python reader.
    pub(in crate::keeper_policy::refresh_preview) fn frozen_retired(
        &self,
        py: &super::Python,
        module: &super::Object<'_>,
        id: &super::Object<'_>,
    ) -> Result<bool> {
        for rows in [&self.historical, &self.validated] {
            let rows = py.json(&serde_json::to_value(rows).map_err(|error| error.to_string())?)?;
            if module
                .method("superseded_map", &[&rows])?
                .method("get", &[id])?
                .truth()?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Both readers must identify the same single row before it can authorize an action.
    pub(in crate::keeper_policy::refresh_preview) fn unique(
        &self,
        id: &str,
    ) -> std::result::Result<&str, &'static str> {
        let historical = self.historical.get(id).map_or(&[][..], Vec::as_slice);
        let validated = self.validated.get(id).map_or(&[][..], Vec::as_slice);
        match (historical, validated) {
            ([original], [visible])
                if original == visible
                    && self
                        .shared
                        .get(id)
                        .is_some_and(|shared| shared.as_slice() == [visible.as_str()]) =>
            {
                Ok(visible)
            }
            _ if historical.len() > 1 || validated.len() > 1 => Err("decision_ambiguous"),
            ([], _) | (_, []) => Err("decision_missing"),
            _ => Err("decision_ambiguous"),
        }
    }

    /// Preserve a frozen multi-row grant only when the complete occurrence list agrees.
    pub(in crate::keeper_policy::refresh_preview) fn agreed_rows(
        &self,
        id: &str,
    ) -> Option<&[String]> {
        let historical = self.historical.get(id)?;
        let validated = self.validated.get(id)?;
        (historical == validated
            && self
                .shared
                .get(id)
                .is_some_and(|shared| shared == validated))
        .then_some(validated.as_slice())
    }
}

/// Ask the frozen named-column reader to interpret one supplied snapshot.
pub(in crate::keeper_policy::refresh_preview) fn named_fields(
    py: &super::Python,
    module: &super::Object<'_>,
    text: &str,
    id: &super::Object<'_>,
) -> Result<BTreeMap<String, String>> {
    let none = py.module("builtins")?.attr("None")?;
    let reader = module.method("DecisionsAdapter", &[&none])?;
    py.with(&reader.method("snapshot", &[])?, |_| {
        reader
            .attr("_local")?
            .attr("snapshot")?
            .method("__setitem__", &[&py.text("text")?, &py.text(text)?])?;
        reader.method("fields", &[id])?.decode_json()
    })
}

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
    let id: Option<String> = module
        .attr("DecisionsAdapter")?
        .method("_canonical", &[&py.text(id)?])?
        .decode_json()?;
    let Some(id) = id else {
        return Ok(Err("decision_missing"));
    };
    let views = DecisionRowViews::parse(py, &module, &log)?;
    let line = match views.unique(&id) {
        Ok(line) => line,
        Err(reason) => return Ok(Err(reason)),
    };
    let cell = py.decode(&module.method("_decision_cell", &[&py.text(line)?])?)?;
    if is_retired(&log.authorization_retired(), &id) || self_retired(&cell) {
        return Ok(Err("decision_withdrawn"));
    }
    Ok(Ok(cell))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;

    /// The feeder's authorization boundary must preserve ambiguity and legacy withdrawal.
    #[test]
    fn feeder_approval_preserves_legacy_refusals_in_mixed_fences() {
        let Some(py) = interpreter_for(
            module_path!(),
            "feeder_approval_preserves_legacy_refusals_in_mixed_fences",
        ) else {
            return;
        };
        let row = "| D-42 | demo | Feeder-Live: fixture fixture-revision | operator | |";
        let check = |text: &str| check_row(&py, &py.text(text).unwrap(), "D-42").unwrap();
        assert_eq!(
            check(row).unwrap().trim(),
            "Feeder-Live: fixture fixture-revision"
        );
        let both_visible = format!("~~~\n```\nexample\n~~~\n```inline```\n{row}");
        assert_eq!(
            check(&both_visible).unwrap().trim(),
            "Feeder-Live: fixture fixture-revision"
        );
        let duplicate = format!("{row}\n~~~\n```\u{2028}| D-042 | demo | duplicate |\n~~~\n");
        assert_eq!(check(&duplicate), Err("decision_ambiguous"));
        let retired = format!("{row}\n~~~\n```\n| D-43 | demo | Withdraws D-42 |\n~~~\n");
        assert_eq!(check(&retired), Err("decision_withdrawn"));
        for marker in ["Superseded:", "Replaced:", "Corrected:"] {
            let retired = row.replace("Feeder-Live:", &format!("{marker} Feeder-Live:"));
            assert_eq!(check(&retired), Err("decision_withdrawn"), "{retired}");
        }
    }
}
