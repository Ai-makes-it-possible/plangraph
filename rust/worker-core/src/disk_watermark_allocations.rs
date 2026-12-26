//! Measure shared Cargo slots and live private targets against the pool budget for each device.
use crate::disk_growth::Measurements;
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
    /// The review-only pool used when the configured primary is under a temporary root.
    pub review_fallback: Option<&'a Path>,
    pub live: &'a [PathBuf],
    pub cap_bytes: u64,
}

pub(super) struct Allocations {
    pub(super) paths: BTreeSet<PathBuf>,
    live: BTreeSet<PathBuf>,
    shared: BTreeSet<PathBuf>,
    growth_roots: BTreeSet<PathBuf>,
    cap_bytes: u64,
    device_caps: BTreeMap<u64, u64>,
}

impl Allocations {
    /// Resolve pool roots, including those whose primary has yet to be created.
    pub(super) fn resolve(input: CargoTargets<'_>) -> Self {
        use crate::cargo_pool::{existing_pool_slots, is_review_slot, DEFAULT_POOL_SLOTS};

        let resolve = |path: &Path| {
            path.canonicalize()
                .ok()
                .or_else(|| crate::workspace_launch::resolved(path).ok())
        };
        let primaries: BTreeSet<_> = input
            .shared
            .iter()
            .filter_map(|path| resolve(path))
            .collect();
        let fallback = input.review_fallback.and_then(resolve);
        let pools = primaries
            .iter()
            .map(|path| (path, false))
            .chain(fallback.iter().map(|path| (path, true)));
        let mut shared = BTreeSet::new();
        let mut growth_roots = BTreeSet::new();
        let mut review = BTreeSet::new();
        let mut device_caps = BTreeMap::<u64, u64>::new();
        for (primary, review_only) in pools {
            for slot in existing_pool_slots(primary) {
                let is_review = is_review_slot(&slot);
                if review_only && !is_review {
                    continue;
                }
                let Ok(slot) = slot.canonicalize() else {
                    continue;
                };
                let Ok(meta) = slot.metadata() else { continue };
                if !review_only {
                    growth_roots.insert(slot.clone());
                }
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
        let mut nested_roots = BTreeSet::new();
        for primary in &primaries {
            for target in crate::private_targets::nested_dirs(primary) {
                let Ok(meta) = target.metadata() else {
                    continue;
                };
                // Idle run targets are reclaimed whole by the pool policy. Split them out
                // of the primary's walk, and charge them only if a process holds them.
                let run_target = target
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(crate::run::record::valid_run_id);
                if !run_target && shared.insert(target.clone()) {
                    let cap = device_caps.entry(meta.dev()).or_default();
                    *cap = cap.saturating_add(input.cap_bytes);
                }
                nested_roots.insert(target);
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
            paths: shared.union(&live).cloned().chain(nested_roots).collect(),
            live,
            shared,
            growth_roots,
            cap_bytes: input.cap_bytes,
            device_caps,
        }
    }

    /// Report per-slot or aggregate breaches proven by measured bytes.
    pub(super) fn breaches(&self, samples: &Measurements) -> Vec<String> {
        let mut devices = BTreeMap::<u64, (u64, bool, Vec<Value>)>::new();
        for (path, &(device, bytes)) in samples {
            if !self.shared.contains(path) && !self.live.contains(path) {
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

    /// Fold diagnostic-only roots into a measured parent to preserve growth attribution.
    pub(super) fn fold_growth(&self, path: &Path) -> bool {
        !self.growth_roots.contains(path)
    }

    /// Cargo may remove directories from an active target during measurement.
    pub(super) fn is_live(&self, path: &Path) -> bool {
        self.live.contains(path)
    }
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
    let allocated = || {
        [
            root.as_path(),
            target.as_path(),
            artifact.as_path(),
            &target.join("debug"),
            &target.join(".rustc_info.json"),
        ]
        .into_iter()
        .map(|path| path.metadata().unwrap().blocks() * 512)
        .sum::<u64>()
    };
    let pass = |now, live: bool| {
        let observed = [target.clone()];
        let cargo = Allocations::resolve(CargoTargets {
            shared: &[],
            review_fallback: None,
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
    let before = allocated();
    fs::write(&artifact, vec![1; 5 << 20]).unwrap();
    let added = allocated() - before;
    let active = pass(101, true);
    assert_eq!(active.len(), 1, "{active:?}");
    assert!(
        active[0].contains(&format!("added_bytes={added} ")),
        "{active:?}"
    );
    assert!(pass(102, false).is_empty());
}

/// An existing slot remains measurable when its primary is missing beneath a symlinked parent.
#[cfg(test)]
#[test]
fn cargo_slot_below_a_missing_primary_is_canonical() {
    let temp = tempfile::tempdir().unwrap();
    let real = temp.path().join("real");
    let alias = temp.path().join("alias");
    let slot = real.join("target-pool/slot-1");
    fs::create_dir_all(&slot).unwrap();
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let cargo = Allocations::resolve(CargoTargets {
        shared: &[alias.join("target")],
        review_fallback: None,
        live: &[],
        cap_bytes: 100,
    });
    let device = slot.metadata().unwrap().dev();
    let events = cargo.breaches(&BTreeMap::from([(
        slot.canonicalize().unwrap(),
        (device, 101),
    )]));
    assert_eq!(events.len(), 1, "{events:?}");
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
