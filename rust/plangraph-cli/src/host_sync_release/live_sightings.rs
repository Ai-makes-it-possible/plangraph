//! When each service was first seen on a replaced file, and which ones are over the limit.
use super::super::state_path;
use std::{
    collections::BTreeMap,
    fs, io,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const SIGHTINGS: &str = "installed-not-live.json";

/// Read first sightings, including from hosts that recorded them before checked Keeper renewal.
pub(super) fn read(home: &Path) -> Result<BTreeMap<String, u64>, String> {
    let path = state_path(home).join(SIGHTINGS);
    match fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", path.display()))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// Keep the first sighting on disk before a protected instance can lose its PID.
pub(super) fn record(
    home: &Path,
    seen: &mut BTreeMap<String, u64>,
    unit: &str,
) -> Result<(), String> {
    if !seen.contains_key(unit) {
        seen.insert(unit.into(), now()?);
        persist(home, seen)?;
    }
    Ok(())
}

/// Persist first sightings so the limit holds across timer runs.
pub(super) fn overdue(
    home: &Path,
    mut seen: BTreeMap<String, u64>,
    not_live: &BTreeMap<String, String>,
    kept: Option<&str>,
    dry_run: bool,
    restarts: bool,
) -> Result<Vec<String>, String> {
    let now = now()?;
    let had_sightings = !seen.is_empty();
    seen.retain(|unit, _| not_live.contains_key(unit) || kept == Some(unit.as_str()));
    for unit in not_live.keys() {
        if restarts || super::protected(unit) {
            seen.entry(unit.clone()).or_insert(now);
        }
    }
    if !dry_run && (had_sightings || !seen.is_empty()) {
        persist(home, &seen)?;
    }
    Ok(expired(&seen, now, restarts))
}

/// Use the same clock for the first sighting and the incident deadline.
fn now() -> Result<u64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|error| error.to_string())
}

/// Readers see either the previous sightings or the complete update.
fn persist(home: &Path, seen: &BTreeMap<String, u64>) -> Result<(), String> {
    let state = state_path(home);
    fs::create_dir_all(&state).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec(seen).map_err(|error| error.to_string())?;
    crate::atomic::write(&state.join(SIGHTINGS), &bytes).map_err(|error| error.to_string())
}

/// Keep the protected units on a 30-minute deadline even when renewal is disabled.
fn expired(seen: &BTreeMap<String, u64>, now: u64, restarts: bool) -> Vec<String> {
    seen.iter()
        .filter_map(|(unit, first)| {
            let minutes = if super::protected(unit) {
                30
            } else if restarts {
                60
            } else {
                return None;
            };
            (now.saturating_sub(*first) > minutes * 60)
                .then(|| format!("{unit} has been installed, not live for over {minutes} minutes"))
        })
        .collect()
}

#[test]
/// Both managed services accrue time even with renewal off.
fn protected_units_cross_the_deadline_only_after_thirty_minutes() {
    let seen = BTreeMap::from([
        (super::KEEPER.to_owned(), 0),
        ("plangraph-state-shadow@fixture.service".to_owned(), 0),
    ]);
    assert!(expired(&seen, 29 * 60, false).is_empty());
    assert!(expired(&seen, 30 * 60, false).is_empty());
    assert_eq!(expired(&seen, 31 * 60, false).len(), 2);
}
