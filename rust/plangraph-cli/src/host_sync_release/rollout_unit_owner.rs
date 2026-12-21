//! Attribute a unit regression to the first-parent change that last shipped the unit.
use super::git;
use crate::deploy_manifest::{scan, stamp::committed_blob, MANIFEST_PATH};
use serde::Deserialize;
use std::{collections::BTreeSet, path::Path};

const UNIT_FAILURE: &str = "newly-failed-units: units newly failed: ";

/// Resolve one owning landing for every recorded unit failure, or withhold the revert.
pub(super) fn revert_revision(repo: &Path, tip: &str, reason: &str) -> Result<String, String> {
    let units: BTreeSet<_> = reason
        .lines()
        .filter_map(|line| line.split_once(UNIT_FAILURE).map(|(_, units)| units))
        .flat_map(|units| units.split(", "))
        .collect();
    if units.is_empty() {
        if reason.contains("newly-failed-units:") {
            return Err("unit failures have no attributable unit names".into());
        }
        return Ok(tip.to_owned());
    }
    let mut owners = BTreeSet::new();
    for unit in units {
        if unit.starts_with('-') || unit.contains(['/', '\\']) || !scan::is_unit_name(unit) {
            return Err("cannot attribute an invalid failed unit name".into());
        }
        owners.insert(find_owner(repo, tip, unit)?);
    }
    if owners.len() != 1 {
        return Err("failed units have changes from different landings".into());
    }
    Ok(owners.pop_first().expect("attributed unit owner"))
}

/// Find the most recent main landing whose first-parent diff changed this family row or unit file.
fn find_owner(repo: &Path, tip: &str, unit: &str) -> Result<String, String> {
    let candidate = manifest_row(repo, tip, unit)?;
    let dir = candidate
        .as_ref()
        .and_then(|row| row.dir.as_deref())
        .unwrap_or("systemd");
    let source = if dir == "." {
        format!("deploy/{unit}")
    } else {
        format!("deploy/{dir}/{unit}")
    };
    let history = git(
        repo,
        &[
            "--literal-pathspecs",
            "log",
            "--first-parent",
            "--full-history",
            "--format=%H %P",
            tip,
            "--",
            MANIFEST_PATH,
            &source,
        ],
    )
    .map_err(|error| error.to_string())?;
    for line in history.lines() {
        let mut objects = line.split_whitespace();
        let Some(sha) = objects.next() else { continue };
        let Some(parent) = objects.next() else {
            continue;
        };
        let changed = git(
            repo,
            &[
                "--literal-pathspecs",
                "diff",
                "--name-only",
                parent,
                sha,
                "--",
                &source,
            ],
        )
        .map_err(|error| error.to_string())?;
        if !changed.is_empty()
            || manifest_row(repo, parent, unit)? != manifest_row(repo, sha, unit)?
        {
            return Ok(sha.to_owned());
        }
    }
    Err(format!(
        "no landed unit file or manifest row change owns {unit}"
    ))
}

#[derive(Deserialize)]
struct ManifestRows {
    #[serde(default)]
    unit: Vec<toml::Spanned<toml::Value>>,
}

#[derive(PartialEq, Eq)]
struct Row {
    dir: Option<String>,
    text: String,
}

/// Read the unit's own TOML table including comments within the row.
fn manifest_row(repo: &Path, sha: &str, unit: &str) -> Result<Option<Row>, String> {
    let Some(bytes) =
        committed_blob(repo, sha, MANIFEST_PATH).map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes).map_err(|error| error.to_string())?;
    let manifest: ManifestRows = toml::from_str(text).map_err(|error| error.to_string())?;
    Ok(manifest
        .unit
        .into_iter()
        .find(|row| {
            let row = row.get_ref();
            row.get("enable").and_then(toml::Value::as_str) == Some(unit)
                || row
                    .get("files")
                    .and_then(toml::Value::as_array)
                    .is_some_and(|files| files.iter().any(|file| file.as_str() == Some(unit)))
        })
        .map(|row| Row {
            dir: row
                .get_ref()
                .get("dir")
                .and_then(toml::Value::as_str)
                .map(str::to_owned),
            text: text[row.span()].trim_end().to_owned(),
        }))
}
