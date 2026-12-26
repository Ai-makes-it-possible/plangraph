//! Compare complete directory measurements from consecutive hygiene passes.
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

/// Rate above which a device reports the five fastest growing measured directories.
const BYTES_PER_HOUR: u64 = 10 << 30;

#[derive(Deserialize, Serialize)]
struct Sample {
    at: u64,
    entries: BTreeMap<PathBuf, (u64, u64)>,
    #[serde(default)]
    stable_roots: bool,
}

#[derive(Serialize)]
struct Directory {
    path: PathBuf,
    bytes_added: u64,
}

/// Persist the latest complete sample and return growth events measured over its predecessor.
/// Without `room` before the write or after its sync the sample is not published.
pub(crate) fn record(
    file: &Path,
    at: u64,
    entries: BTreeMap<PathBuf, (u64, u64)>,
    room: &dyn Fn() -> bool,
) -> io::Result<Vec<String>> {
    let mut events = Vec::new();
    let previous: Option<Sample> = match fs::read(file) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(previous) => Some(previous),
            Err(error) => {
                events.push(format!(
                    "disk growth baseline replaced: invalid sample at line {} column {}",
                    error.line(),
                    error.column()
                ));
                None
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if previous.as_ref().is_some_and(|old| old.at >= at) {
        return Ok(Vec::new());
    }
    let sample = Sample {
        at,
        entries,
        stable_roots: true,
    };
    // Earlier samples split out targets only while Cargo held them.
    if let Some(old) = previous.filter(|old| old.stable_roots) {
        let seconds = at - old.at;
        let mut growing = BTreeMap::<u64, Vec<Directory>>::new();
        for (path, &(device, bytes)) in &sample.entries {
            if let Some(&(_, old_bytes)) = old
                .entries
                .get(path)
                .filter(|(old_device, _)| *old_device == device)
            {
                let bytes_added = bytes.saturating_sub(old_bytes);
                if bytes_added > 0 {
                    growing.entry(device).or_default().push(Directory {
                        path: path.clone(),
                        bytes_added,
                    });
                }
            }
        }
        for (device, mut dirs) in growing {
            let total: u128 = dirs.iter().map(|dir| u128::from(dir.bytes_added)).sum();
            if total * 3600 > u128::from(BYTES_PER_HOUR) * u128::from(seconds) {
                dirs.sort_by(|a, b| {
                    b.bytes_added
                        .cmp(&a.bytes_added)
                        .then_with(|| a.path.cmp(&b.path))
                });
                dirs.truncate(5);
                events.push(format!("disk growth device={device} interval_s={seconds} added_bytes={total} directories={}", serde_json::to_string(&dirs)?));
            }
        }
    }
    let bytes = serde_json::to_vec(&sample)?;
    crate::run::record_io::atomic_write_private_checked(file, &bytes, &|| {
        crate::cargo_size::in_time(room)
    })?;
    Ok(events)
}

/// A malformed baseline is replaced so the next complete sample can measure growth.
#[test]
fn round2_disk_growth_recovers_unreadable_baseline() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("growth.json");
    let measured = folder.path().join("measured");
    fs::write(&file, b"{\"old_schema\":true}").unwrap();
    assert!(record(
        &file,
        1,
        BTreeMap::from([(measured.clone(), (1, 0))]),
        &|| true
    )
    .unwrap()
    .iter()
    .any(|event| event.contains("baseline")));
    assert!(record(
        &file,
        2,
        BTreeMap::from([(measured, (1, 1 << 30))]),
        &|| true
    )
    .unwrap()
    .iter()
    .any(|event| event.contains("added_bytes=")));
}
