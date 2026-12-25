//! When each service was first seen on a replaced file, and which ones are over the limit.
use super::super::state_path;
use std::{
    collections::BTreeMap,
    fs, io,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const OVERDUE_SECS: u64 = 60 * 60;
const SIGHTINGS: &str = "installed-not-live.json";

/// Persist first sightings so the limit holds across timer runs.
pub(super) fn overdue(
    home: &Path,
    not_live: &BTreeMap<String, String>,
    kept: Option<&str>,
    dry_run: bool,
) -> Result<Vec<String>, String> {
    let path = state_path(home).join(SIGHTINGS);
    let mut seen: BTreeMap<String, u64> = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("{}: {error}", path.display()))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs();
    let had_sightings = !seen.is_empty();
    seen.retain(|unit, _| not_live.contains_key(unit) || kept == Some(unit.as_str()));
    for unit in not_live.keys() {
        seen.entry(unit.clone()).or_insert(now);
    }
    if !dry_run && (had_sightings || !seen.is_empty()) {
        fs::create_dir_all(state_path(home)).map_err(|error| error.to_string())?;
        let bytes = serde_json::to_vec(&seen).map_err(|error| error.to_string())?;
        crate::atomic::write(&path, &bytes).map_err(|error| error.to_string())?;
    }
    Ok(seen
        .iter()
        .filter(|(_, first)| now.saturating_sub(**first) > OVERDUE_SECS)
        .map(|(unit, _)| format!("{unit} has run a replaced file for over 60 minutes"))
        .collect())
}
