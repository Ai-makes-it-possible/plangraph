//! Refuse `Plan-Item` for an item whose done points are not all proved.
//!
//! The done text comes from the Keeper snapshot; no network is used. An item that the snapshot
//! does not hold gets a warning and no refusal.

use pg_policy::git;
use pg_worker_core::done_proofs::{draft, file_of, parse, points, Point};
use regex::Regex;
use serde_json::Value;
use std::{env, fs, path::PathBuf};

/// The setting that starts the check: commits dated before 2026-12-25 UTC are not judged.
pub const REQUIRED_SINCE: i64 = 1_798_156_800;
const SNAPSHOT: &str = "PLANGRAPH_KEEPER_SNAPSHOT";
const PUBLISHED: &str = ".local/share/plangraph/plan.snapshot.json";

/// The items of the configured snapshot, else of the published one; `None` without a snapshot.
fn items() -> Result<Option<Vec<Value>>, String> {
    let configured = env::var_os(SNAPSHOT);
    let Some(path) = configured
        .clone()
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(PUBLISHED)))
    else {
        return Ok(None);
    };
    if configured.is_none() && !path.exists() {
        return Ok(None);
    }
    let read = fs::read(&path)
        .map_err(|error| error.to_string())
        .and_then(|data| serde_json::from_slice::<Value>(&data).map_err(|error| error.to_string()))
        .and_then(|mut snapshot| match snapshot["items"].take() {
            Value::Array(items) => Ok(items),
            _ => Err("missing items array".to_owned()),
        });
    match read {
        Ok(items) => Ok(Some(items)),
        Err(error) if configured.is_some() => Err(format!("{SNAPSHOT}: {error}")),
        Err(error) => {
            println!("warning: done points not checked: published Keeper snapshot: {error}");
            Ok(None)
        }
    }
}

/// The keys that commits of the range, dated after the rule, name as complete.
fn claimed(base: &str, head: &str) -> Result<Vec<String>, String> {
    let log = git(&[
        "log",
        "--no-notes",
        "-z",
        "--format=%ct%n%(trailers:key=Plan-Item,valueonly,unfold=true)",
        "--end-of-options",
        &format!("{base}..{head}"),
        "--",
    ])?;
    let mut keys = Vec::new();
    for record in log.split_terminator('\0') {
        let mut lines = record.lines();
        let dated = lines.next().and_then(|time| time.parse::<i64>().ok());
        if dated.is_some_and(|time| time < REQUIRED_SINCE) {
            continue;
        }
        keys.extend(
            lines
                .map(str::trim)
                .filter(|key| !key.is_empty())
                .map(str::to_owned),
        );
    }
    keys.sort();
    keys.dedup();
    Ok(keys)
}

/// Why `path::name` does not point at a test or function of the head.
fn unproved(head: &str, proof: &str) -> Option<String> {
    let Some((path, name)) = proof.split_once("::") else {
        return Some(format!("proof \"{proof}\" is not path::test_or_function"));
    };
    let name = name.rsplit("::").next().unwrap_or_default();
    let Ok(text) = git(&["show", "--end-of-options", &format!("{head}:{path}")]) else {
        return Some(format!("proof path {path} does not exist in the head"));
    };
    let escaped = regex::escape(name);
    let defined = Regex::new(&format!(
        r"(?m)\b(?:fn|def|class|function)\s+{escaped}\b|^\s*{escaped}\s*\(\)"
    ))
    .is_ok_and(|definition| !name.is_empty() && definition.is_match(&text));
    (!defined).then(|| format!("{name} is not a test or function in {path}"))
}

/// What is wrong with one item's proof file against its done points.
fn faults(head: &str, key: &str, wanted: &[String]) -> Vec<String> {
    let file = file_of(key);
    let Ok(text) = git(&["show", "--end-of-options", &format!("{head}:{file}")]) else {
        return vec![format!(
            "{key}: no proof file {file}; write it from `pg-policy --done-proofs-draft {key}`"
        )];
    };
    let found: Vec<Point> = match parse(&text) {
        Ok((item, points)) if item == key => points,
        Ok((item, _)) => return vec![format!("{key}: {file} names another item, {item}")],
        Err(error) => return vec![format!("{key}: {file}: {error}")],
    };
    let mut faults = Vec::new();
    for want in wanted {
        let mut entries = found.iter().filter(|point| &point.text == want).peekable();
        if entries.peek().is_none() {
            faults.push(format!("{key}: no proof for done point \"{want}\""));
        }
        for point in entries {
            let fault = match point.state.as_str() {
                "missing" => Some("is missing".to_owned()),
                "live" if point.proof.is_empty() => Some("names no live fact to read".to_owned()),
                "live" => None,
                _ => unproved(head, &point.proof),
            };
            if let Some(fault) = fault {
                faults.push(format!("{key}: done point \"{want}\": {fault}"));
            }
        }
    }
    for point in found.iter().filter(|point| !wanted.contains(&point.text)) {
        faults.push(format!(
            "{key}: \"{}\" is not a point of the done text (the text changed or was reworded)",
            point.text
        ));
    }
    faults
}

/// Refusals for the range; warnings are printed and refuse nothing.
pub(super) fn check(base: &str, head: &str) -> Result<Vec<String>, String> {
    let keys = claimed(base, head)?;
    if keys.is_empty() {
        return Ok(vec![]);
    }
    let items = items()?;
    let mut refusals = Vec::new();
    for key in keys {
        let item = items
            .iter()
            .flatten()
            .find(|item| item["key"].as_str() == Some(&key));
        let Some(item) = item else {
            println!(
                "warning: {key}: not in a Keeper snapshot, so its done points are not checked"
            );
            continue;
        };
        // A closed item in the range is landed history, not a claim of this change.
        if matches!(item["state"].as_str(), Some("done" | "cancelled")) {
            continue;
        }
        let wanted = points(item["done_criteria"].as_str().unwrap_or_default());
        if wanted.is_empty() {
            println!("warning: {key}: the item has no done text to check");
            continue;
        }
        refusals.extend(faults(head, &key, &wanted));
    }
    if !refusals.is_empty() {
        refusals.push(
            "An item with a point that has no proof lands with the trailer Plan-Item-Part instead of Plan-Item."
                .to_owned(),
        );
    }
    Ok(refusals)
}

/// `--done-proofs BASE HEAD`.
pub(super) fn run(args: &[String]) -> Result<Vec<String>, String> {
    let [base, head] = args else {
        return Err("--done-proofs needs BASE HEAD".into());
    };
    check(base, head)
}

/// `--done-proofs-draft KEY`: print the proof file that the writer fills in.
pub(super) fn print_draft(args: &[String]) -> Result<Vec<String>, String> {
    let [key] = args else {
        return Err("--done-proofs-draft needs KEY".into());
    };
    let items = items()?.ok_or("no Keeper snapshot is available")?;
    let done = items
        .iter()
        .find(|item| item["key"].as_str() == Some(key))
        .and_then(|item| item["done_criteria"].as_str())
        .ok_or_else(|| format!("{key}: not in the Keeper snapshot or without a done text"))?;
    print!("{}", draft(key, done));
    Ok(vec![])
}
