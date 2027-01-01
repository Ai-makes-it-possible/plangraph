//! Return the decision document or exact rows for shell and session readers.
use super::{home, id_key, log_text, read_document, row_cells, source, DecisionLog, Source};
use crate::{decision_record::DATA_REPO_ENV, land::go_publish_snapshot::decision_snapshot};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::Path,
};

/// Resolve the configured source and finish all checks before writing any bytes.
pub(super) fn run(env: &BTreeMap<String, String>, args: &[String]) -> Result<(), String> {
    let (repo, ids) = arguments(args)?;
    let home = home(env);
    let document = read_source(env, &home, repo)?;
    let document = log_text(document.as_bytes())?;
    if document.trim().is_empty() {
        return Err("decision document is empty".into());
    }
    let log = DecisionLog::parse(document)?;
    let selected;
    let (text, selected_ids) = if ids.is_empty() {
        (document, Vec::new())
    } else {
        let (rows, selected_ids) = select_rows(&log, ids)?;
        selected = rows;
        (selected.as_str(), selected_ids)
    };
    let mut output = io::stdout().lock();
    output
        .write_all(text.as_bytes())
        .and_then(|()| output.flush())
        .map_err(|error| format!("cannot write decision text: {error}"))?;
    for (id, retiring) in selected_retirements(&log, &selected_ids) {
        eprintln!("decision: D-{id} is withdrawn or superseded by D-{retiring}");
    }
    Ok(())
}

/// Resolve one authoritative document without consulting a local file or falling back.
pub(super) fn read_source(
    env: &BTreeMap<String, String>,
    home: &Path,
    repo: Option<&str>,
) -> Result<String, String> {
    match source(home, env)? {
        Source::Log => {
            let repo = repo
                .or_else(|| env.get(DATA_REPO_ENV).map(String::as_str))
                .filter(|dir| !dir.is_empty())
                .ok_or_else(|| format!("give --data-repo or set {DATA_REPO_ENV}"))?;
            decision_snapshot(Path::new(repo)).map(|(_, text)| text)
        }
        Source::Keeper => read_document(home, env),
    }
}

/// Accept one optional data checkout and deduplicate IDs while keeping their spelling for errors.
fn arguments(args: &[String]) -> Result<(Option<&str>, BTreeMap<&str, &str>), String> {
    let mut rest = args.iter().map(String::as_str);
    let mut repo = None;
    let mut ids = BTreeMap::new();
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
                ids.entry(id_key(&id[2..])).or_insert(id);
            }
            _ => return Err(format!("expected --data-repo DIR or a D-ID, got {arg:?}")),
        }
    }
    Ok((repo, ids))
}

/// Return each requested physical row and its original ID in document order.
fn select_rows<'a>(
    log: &DecisionLog<'a>,
    requested: BTreeMap<&str, &str>,
) -> Result<(String, Vec<&'a str>), String> {
    let mut remaining = requested.clone();
    let mut output = String::new();
    let mut selected = Vec::new();
    let mut physical = log.physical_starts().peekable();
    for (line, segment) in log.segments() {
        let Some((id, _)) = row_cells(line) else {
            continue;
        };
        let key = id_key(id);
        let Some(request) = requested.get(key) else {
            continue;
        };
        if remaining.remove(key).is_none() {
            return Err(format!("decision {request} is ambiguous in the document"));
        }
        while physical
            .peek()
            .is_some_and(|(row, _)| row.as_ptr() < segment.as_ptr())
        {
            physical.next();
        }
        let Some((row, _)) = physical
            .peek()
            .filter(|(row, _)| std::ptr::eq(row.as_ptr(), segment.as_ptr()))
        else {
            return Err(format!(
                "decision {request} does not begin on a physical row"
            ));
        };
        selected.push(id);
        output.push_str(row);
    }
    if remaining.is_empty() {
        Ok((output, selected))
    } else {
        Err(format!(
            "decision IDs missing from the document: {}",
            remaining.into_values().collect::<Vec<_>>().join(", ")
        ))
    }
}

/// Find retiring decisions for requested numeric rows only.
fn selected_retirements<'a>(
    log: &DecisionLog<'a>,
    selected: &[&'a str],
) -> BTreeSet<(&'a str, &'a str)> {
    let ids: BTreeMap<_, _> = selected
        .iter()
        .filter_map(|&id| id.parse::<u64>().ok().map(|number| (number, id)))
        .collect();
    if ids.is_empty() {
        return BTreeSet::new();
    }
    log.retirements()
        .filter_map(|(number, retiring)| ids.get(&number).map(|&id| (id, retiring)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision_ledger::{document_text, validate_response};
    use serde_json::json;

    /// A complete Keeper reply preserves row bytes and identifies the retiring decision.
    #[test]
    fn keeper_reply_preserves_decision_bytes() {
        let whole = "| D-042 | demo | Withdraws D-41 |\n| D-41 | demo |  archived  |";
        let reply = json!({"source":"keeper", "withheld":0, "partial":false, "document":whole});
        validate_response(&reply, "fixture", false).unwrap();
        let text = document_text(&reply, "fixture").unwrap();
        assert_eq!(text.as_bytes(), whole.as_bytes());
        let log = DecisionLog::parse(&text).unwrap();
        let (rows, ids) = select_rows(&log, BTreeMap::from([("41", "D-41")])).unwrap();
        assert_eq!(rows, "| D-41 | demo |  archived  |");
        assert_eq!(
            selected_retirements(&log, &ids),
            BTreeSet::from([("41", "042")])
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

    /// A zero withheld count cannot substitute for the explicit completeness marker.
    #[test]
    fn authority_requires_explicit_complete_keeper_metadata() {
        let mut reply = json!({"source":"keeper", "withheld":0, "document":"| D-41 | demo |"});
        assert!(validate_response(&reply, "fixture", false).is_err());
        for malformed in [json!(null), json!(0), json!("false")] {
            reply["partial"] = malformed;
            assert!(validate_response(&reply, "fixture", false).is_err());
        }
        reply["partial"] = json!(false);
        assert!(validate_response(&reply, "fixture", false).is_ok());
    }
}
