//! Return the decision document or exact rows for shell and session readers.
use super::{home, log_text, read_document, row_cells, source, Source};
use crate::{decision_record::DATA_REPO_ENV, land::go_publish_snapshot::decision_snapshot};
use pg_worker_core::review_split::unquoted_lines;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::Path,
};

/// Resolve the configured source and finish all checks before writing any bytes.
pub(super) fn run(env: &BTreeMap<String, String>, args: &[String]) -> Result<(), String> {
    let (repo, ids) = arguments(args)?;
    let home = home(env);
    let document = match source(&home, env)? {
        Source::Log => {
            let repo = repo
                .or_else(|| env.get(DATA_REPO_ENV).map(String::as_str))
                .filter(|dir| !dir.is_empty())
                .ok_or_else(|| format!("give --data-repo or set {DATA_REPO_ENV}"))?;
            decision_snapshot(Path::new(repo))?.1
        }
        Source::Keeper => read_document(&home, env)?,
    };
    let document = log_text(document.as_bytes())?;
    if document.trim().is_empty() {
        return Err("decision document is empty".into());
    }
    let selected;
    let text = if ids.is_empty() {
        document
    } else {
        selected = select_rows(document, ids)?;
        &selected
    };
    let mut output = io::stdout().lock();
    output
        .write_all(text.as_bytes())
        .and_then(|()| output.flush())
        .map_err(|error| format!("cannot write decision text: {error}"))
}

/// Accept one optional data checkout and a set of exact, case-sensitive IDs.
fn arguments(args: &[String]) -> Result<(Option<&str>, BTreeSet<&str>), String> {
    let mut rest = args.iter().map(String::as_str);
    let mut repo = None;
    let mut ids = BTreeSet::new();
    while let Some(arg) = rest.next() {
        match arg {
            "--data-repo" if repo.is_none() => {
                repo = Some(
                    rest.next()
                        .filter(|dir| !dir.is_empty() && !dir.starts_with("--"))
                        .ok_or("--data-repo needs a directory")?,
                );
            }
            "--data-repo" => return Err("--data-repo is given twice".into()),
            id if id.starts_with("D-") => {
                ids.insert(&id[2..]);
            }
            _ => return Err(format!("expected --data-repo DIR or a D-ID, got {arg:?}")),
        }
    }
    Ok((repo, ids))
}

/// Return one physical row per requested ID in document order, preserving its line ending.
fn select_rows(document: &str, requested: BTreeSet<&str>) -> Result<String, String> {
    let mut remaining = requested.clone();
    let mut output = String::new();
    for line in unquoted_lines(document) {
        let Some((id, _)) = row_cells(line) else {
            continue;
        };
        if !requested.contains(id) {
            continue;
        }
        if !remaining.remove(id) {
            return Err(format!("decision D-{id} is ambiguous in the document"));
        }
        output.push_str(line);
        // The line borrows the original document, which has only LF delimiters.
        if line.as_bytes().as_ptr_range().end != document.as_bytes().as_ptr_range().end {
            output.push('\n');
        }
    }
    if remaining.is_empty() {
        Ok(output)
    } else {
        Err(format!(
            "decision IDs missing from the document: {}",
            remaining
                .into_iter()
                .map(|id| format!("D-{id}"))
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision_ledger::{document_text, validate_response};
    use serde_json::json;

    /// A complete Keeper reply carries the same bytes as the plain document it represents.
    #[test]
    fn keeper_reply_preserves_decision_bytes() {
        let whole = "| D-42 | demo | Withdraws D-41 |\n| D-41 | demo |  archived  |";
        let reply = json!({"source":"keeper", "withheld":0, "partial":false, "document":whole});
        validate_response(&reply, "fixture", false).unwrap();
        let text = document_text(&reply, "fixture").unwrap();
        assert_eq!(text.as_bytes(), whole.as_bytes());
        assert_eq!(
            select_rows(&text, BTreeSet::from(["41"])).unwrap(),
            "| D-41 | demo |  archived  |"
        );
    }

    /// A partial reply with zero withheld rows still cannot supply decision text.
    #[test]
    fn partial_keeper_reply_refuses_text() {
        let reply =
            json!({"source":"keeper", "withheld":0, "partial":true, "document":"| D-41 | demo |"});
        let error = validate_response(&reply, "fixture", false).unwrap_err();
        assert!(error.contains("partial"), "{error}");
    }
}
