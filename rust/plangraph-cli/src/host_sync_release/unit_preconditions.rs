//! Site inputs and owner holds for user units in the pinned release.
use super::units::{query, unit_destination};
use crate::deploy_manifest::{live, scan, UnitEntry};
use crate::land::deploy_host::Sys;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

pub(super) const MISSING_INPUTS: &str = "missing site inputs";

/// Return the unit to disarm for an explicit owner marker.
pub(super) fn hold_marker(
    entry: &UnitEntry,
    home: &Path,
    unit: &str,
) -> io::Result<Option<String>> {
    let marker = entry
        .hold_file
        .as_ref()
        .map(|name| home.join(".config/plangraph").join(name).try_exists())
        .transpose()?
        .unwrap_or(false);
    Ok((marker || live::unit_owner_hold(&entry.name, home))
        .then(|| timer(entry).unwrap_or(unit).to_owned()))
}

/// Detect a previously installed timer disabled by its operator.
pub(super) fn disabled_timer(entry: &UnitEntry, dir: &Path, sys: &dyn Sys) -> io::Result<bool> {
    let Some(timer) = timer(entry) else {
        return Ok(false);
    };
    // A timer absent before publication is eligible for initial enablement.
    Ok(unit_destination(&dir.join(timer))?.is_some()
        && matches!(
            query(sys, &["is-enabled", timer])?.1.trim(),
            "disabled" | "masked" | "masked-runtime"
        ))
}

/// Select the timer associated with the family's service.
fn timer(entry: &UnitEntry) -> Option<&str> {
    entry
        .files
        .iter()
        .find(|name| name.ends_with(".timer"))
        .map(String::as_str)
}

/// Name unavailable files and incomplete site configuration without exposing values.
pub(super) fn missing(
    entry: &UnitEntry,
    home: &Path,
    members: &BTreeMap<&str, Vec<u8>>,
) -> Vec<String> {
    let mut optional = BTreeMap::new();
    for bytes in members.values() {
        if let Ok(text) = std::str::from_utf8(bytes) {
            for (name, is_optional) in scan::environment_files(text) {
                optional
                    .entry(name)
                    .and_modify(|prior| *prior &= is_optional)
                    .or_insert(is_optional);
            }
        }
    }
    let mut absent: Vec<_> = entry
        .env_files
        .iter()
        .chain(&entry.config_files)
        .filter(|names| {
            !names
                .split('|')
                .any(|name| optional.get(name) == Some(&true) || usable(&resolve(home, name)))
        })
        .cloned()
        .collect();
    if entry.name == "og-memory-copy" && absent.is_empty() {
        absent.extend(memory_inputs(home));
    }
    absent
}

/// Match the shipped user units' path expansion.
fn resolve(home: &Path, name: &str) -> PathBuf {
    if let Some(path) = name.strip_prefix("%h/") {
        home.join(path)
    } else if Path::new(name).is_absolute() {
        PathBuf::from(name)
    } else {
        home.join(".config/plangraph").join(name)
    }
}

/// Require a readable file and avoid opening a directory or special file.
fn usable(path: &Path) -> bool {
    path.is_file() && fs::File::open(path).is_ok()
}

/// Validate the Omnigraph copy's graph and credential path without opening the credential.
fn memory_inputs(home: &Path) -> Vec<String> {
    let Ok(body) = fs::read_to_string(resolve(home, "og-memory.env")) else {
        return vec!["readable og-memory.env".into()];
    };
    let Ok(fields) =
        pg_worker_core::remote_steps::parse_env_file(body.trim_start_matches('\u{feff}'))
    else {
        return vec!["valid og-memory.env".into()];
    };
    let fields: BTreeMap<_, _> = fields.into_iter().collect();
    let mut missing = Vec::new();
    if fields
        .get("OG_MEMORY_BASE_URL")
        .and_then(|value| value.parse::<ureq::http::Uri>().ok())
        .is_none_or(|url| url.path().trim_end_matches('/') != "/graphs/plangraph")
    {
        missing.push("OG_MEMORY_BASE_URL for the plangraph graph".into());
    }
    if fields.get("OG_MEMORY_TOKEN_FILE").is_none_or(|value| {
        let path = Path::new(value);
        !path.is_absolute() || !path.is_file()
    }) {
        missing.push("OG_MEMORY_TOKEN_FILE".into());
    }
    missing
}
