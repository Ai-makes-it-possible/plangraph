//! Measure shared Cargo slots and live private targets against the pool budget for each device.
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// Cargo allocations known to this hygiene pass, with its configured per-slot cap.
pub struct CargoTargets<'a> {
    pub shared: &'a [PathBuf],
    pub live: &'a [PathBuf],
    pub cap_bytes: u64,
}

pub(super) type Measurements = BTreeMap<PathBuf, (u64, u64)>;

pub(super) struct Allocations {
    pub(super) paths: BTreeSet<PathBuf>,
    live: BTreeSet<PathBuf>,
    shared: BTreeSet<PathBuf>,
    cap_bytes: u64,
    device_caps: BTreeMap<u64, u64>,
}

impl Allocations {
    /// Canonicalize pool and target paths and count each shared slot or review budget once.
    pub(super) fn resolve(input: CargoTargets<'_>) -> Self {
        use crate::cargo_pool::{existing_pool_slots, is_review_slot, DEFAULT_POOL_SLOTS};

        let primaries: BTreeSet<_> = input
            .shared
            .iter()
            .map(|path| path.canonicalize().unwrap_or_else(|_| path.clone()))
            .collect();
        let mut shared = BTreeSet::new();
        let mut review = BTreeSet::new();
        let mut device_caps = BTreeMap::<u64, u64>::new();
        for primary in primaries {
            for slot in existing_pool_slots(&primary) {
                let Ok(meta) = slot.metadata() else { continue };
                let is_review = is_review_slot(&slot);
                if shared.insert(slot) {
                    let slots = if is_review {
                        if review.insert((meta.dev(), primary.clone())) {
                            DEFAULT_POOL_SLOTS as u64
                        } else {
                            0
                        }
                    } else {
                        1
                    };
                    let cap = device_caps.entry(meta.dev()).or_default();
                    *cap = cap.saturating_add(input.cap_bytes.saturating_mul(slots));
                }
            }
        }
        let live: BTreeSet<_> = input
            .live
            .iter()
            .filter_map(|path| {
                let path = path.canonicalize().ok()?;
                (crate::private_targets::owned(&path).unwrap_or(false)
                    && crate::private_targets::cargo_target(&path))
                .then_some(path)
            })
            .collect();
        Self {
            paths: shared.union(&live).cloned().collect(),
            live,
            shared,
            cap_bytes: input.cap_bytes,
            device_caps,
        }
    }

    /// Report per-slot or aggregate breaches proven by measured bytes.
    pub(super) fn breaches(&self, samples: &Measurements) -> Vec<String> {
        let mut devices = BTreeMap::<u64, (u64, bool, Vec<Value>)>::new();
        for (path, &(device, bytes)) in samples {
            if !self.paths.contains(path) {
                continue;
            }
            let (known, oversized, targets) = devices.entry(device).or_default();
            *known = known.saturating_add(bytes);
            let over_cap = bytes > self.cap_bytes;
            *oversized |= over_cap;
            targets.push(json!({
                "path": crate::disk_hygiene::display_path(path),
                "bytes": bytes,
                "over_cap": over_cap
            }));
        }

        devices
            .into_iter()
            .filter_map(|(device, (known, oversized, targets))| {
                let cap = self
                    .device_caps
                    .get(&device)
                    .copied()
                    .unwrap_or(self.cap_bytes);
                (oversized || known > cap).then(|| {
                    let row = json!({
                        "device": device,
                        "known_bytes": known,
                        "cap_bytes": cap,
                        "slot_cap_bytes": self.cap_bytes,
                        "targets": targets
                    });
                    format!("cargo allocation cap {row}")
                })
            })
            .collect()
    }

    /// A target observed only while held may disappear from the list between passes.
    pub(super) fn live_only(&self, path: &Path) -> bool {
        self.live.contains(path) && !self.shared.contains(path)
    }

    /// Cargo may remove directories from an active target during measurement.
    pub(super) fn is_live(&self, path: &Path) -> bool {
        self.live.contains(path)
    }
}

/// Credit live-only nested roots back to their nearest persistent root for growth comparisons.
pub(super) fn stable_growth(
    mut samples: Measurements,
    live_only: &BTreeSet<PathBuf>,
) -> Measurements {
    for target in live_only {
        let Some((device, bytes)) = samples.get(target).copied() else {
            continue;
        };
        let parent = target.ancestors().skip(1).find(|parent| {
            !live_only.contains(*parent) && samples.get(*parent).is_some_and(|row| row.0 == device)
        });
        if let Some(parent) = parent {
            let parent_bytes = &mut samples.get_mut(parent).expect("sampled root").1;
            *parent_bytes = parent_bytes.saturating_add(bytes);
            samples.remove(target);
        }
    }
    samples
}

#[cfg(test)]
use std::fs;

#[cfg(test)]
/// Live target discovery must not change the attribution of the enclosing root's growth.
#[test]
fn live_target_growth_stays_with_its_configured_root() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    let root = temp.path().join("root");
    let target = root.join("target");
    fs::create_dir_all(target.join("debug")).unwrap();
    fs::write(target.join(".rustc_info.json"), "{}").unwrap();
    let artifact = target.join("debug/artifact");
    fs::write(&artifact, vec![1; 1 << 20]).unwrap();
    let pass = |now, live: bool| {
        let observed = [target.clone()];
        let cargo = Allocations::resolve(CargoTargets {
            shared: &[],
            live: if live { &observed } else { &[] },
            cap_bytes: u64::MAX,
        });
        super::record_measurements(
            &state,
            std::iter::once((root.as_path(), false))
                .chain(cargo.paths.iter().map(|path| (path.as_path(), true))),
            now,
            |_| Ok((40, 100)),
            &|| true,
            &[],
            Some(&cargo),
        )
        .unwrap()
    };
    assert!(pass(100, false).is_empty());
    fs::write(artifact, vec![1; 5 << 20]).unwrap();
    let active = pass(101, true);
    assert_eq!(active.len(), 1, "{active:?}");
    assert!(active[0].contains("added_bytes=4194304"), "{active:?}");
    assert!(pass(102, false).is_empty());
}

/// Count one root's exclusive allocated bytes, tolerating removals inside active targets.
pub(super) fn allocated(
    path: &Path,
    device: u64,
    roots: &BTreeMap<PathBuf, u64>,
    live: bool,
    room: &impl Fn() -> bool,
) -> io::Result<u64> {
    let mut seen = HashSet::new();
    let mut bytes = 0u64;
    crate::cargo_size::walk(path, &|| room(), live, &mut |candidate, meta| {
        if meta.dev() != device
            || (candidate != path && roots.contains_key(candidate))
            || ((meta.is_dir() || meta.nlink() > 1) && !seen.insert(meta.ino()))
        {
            return false;
        }
        bytes = bytes.saturating_add(meta.blocks().saturating_mul(512));
        true
    })?;
    Ok(bytes)
}
