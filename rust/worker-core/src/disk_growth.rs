//! Compare complete directory measurements from consecutive hygiene passes.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

/// Rate above which a device reports the five fastest growing measured directories.
const BYTES_PER_HOUR: u64 = 10 << 30;

#[derive(Deserialize, Serialize)]
struct Sample {
    at: u64,
    entries: Measurements,
    #[serde(default)]
    stable_roots: bool,
}

pub(super) type Measurements = BTreeMap<PathBuf, (u64, u64)>;

/// Credit split roots to their nearest unsplit ancestor on the same device.
pub(super) fn fold_nested(mut entries: Measurements, split: &BTreeSet<PathBuf>) -> Measurements {
    for target in split {
        let Some((device, bytes)) = entries.get(target).copied() else {
            continue;
        };
        let parent = target.ancestors().skip(1).find(|parent| {
            !split.contains(*parent) && entries.get(*parent).is_some_and(|row| row.0 == device)
        });
        if let Some(parent) = parent {
            let parent_bytes = &mut entries.get_mut(parent).expect("sampled root").1;
            *parent_bytes = parent_bytes.saturating_add(bytes);
            entries.remove(target);
        }
    }
    entries
}

/// Compare an unversioned baseline at roots known to both samples.
fn fold_unmatched(entries: &Measurements, other: &Measurements) -> Measurements {
    let unmatched = entries
        .keys()
        .filter(|path| !other.contains_key(*path))
        .cloned()
        .collect();
    fold_nested(entries.clone(), &unmatched)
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
    entries: Measurements,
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
    if let Some(old) = previous {
        let seconds = at - old.at;
        // Older samples may have recorded the same bytes under different nested roots.
        let (prior, current) = if old.stable_roots {
            (old.entries, std::borrow::Cow::Borrowed(&sample.entries))
        } else {
            let prior = fold_unmatched(&old.entries, &sample.entries);
            let current = fold_unmatched(&sample.entries, &old.entries);
            (prior, std::borrow::Cow::Owned(current))
        };
        let mut growing = BTreeMap::<u64, Vec<Directory>>::new();
        for (path, &(device, bytes)) in current.iter() {
            if let Some(&(_, old_bytes)) = prior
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

/// A split baseline needs to be folded before comparing it with an enclosing root.
#[test]
fn legacy_split_baseline_does_not_mistake_reattribution_for_growth() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("growth.json");
    let root = folder.path().join("measured");
    let entries = |bytes| BTreeMap::from([(root.clone(), (1, bytes))]);
    let mut split = entries(0);
    split.insert(root.join("target"), (1, 1 << 30));
    fs::write(
        &file,
        serde_json::to_vec(&serde_json::json!({"at": 1, "entries": split})).unwrap(),
    )
    .unwrap();
    assert!(record(&file, 2, entries(1 << 30), &|| true)
        .unwrap()
        .is_empty());
    let events = record(&file, 3, entries(2 << 30), &|| true).unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(events[0].contains("added_bytes=1073741824 "));
}

/// A comparable baseline from the installed release can report growth on the first new pass.
#[test]
fn legacy_comparable_baseline_reports_growth_immediately() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("growth.json");
    let root = folder.path().join("measured");
    let entries = |bytes| BTreeMap::from([(root.clone(), (1, bytes))]);
    fs::write(
        &file,
        serde_json::to_vec(&serde_json::json!({"at": 1, "entries": entries(0)})).unwrap(),
    )
    .unwrap();
    let events = record(&file, 2, entries(1 << 30), &|| true).unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(events[0].contains("added_bytes=1073741824 "));
}
