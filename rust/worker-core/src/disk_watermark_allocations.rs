//! Charge shared Cargo caches and observed private targets to the same device cap.
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

/// Cargo allocations known to this hygiene pass, with its configured cache cap.
pub struct CargoTargets<'a> {
    pub shared: &'a [PathBuf],
    pub live: &'a [PathBuf],
    pub cap_bytes: u64,
}

pub(super) struct Allocations {
    pub(super) paths: BTreeSet<PathBuf>,
    cap_bytes: u64,
}

impl Allocations {
    /// Use canonical roots so aliases of shared or private targets do not add another charge.
    pub(super) fn resolve(input: CargoTargets<'_>) -> Self {
        let shared = super::configured_paths([], input.shared, &[])
            .into_iter()
            .map(|path| path.canonicalize().unwrap_or(path));
        let live = input.live.iter().filter_map(|path| {
            let path = path.canonicalize().ok()?;
            (crate::private_targets::owned(&path).unwrap_or(false)
                && crate::private_targets::cargo_target(&path))
            .then_some(path)
        });
        Self {
            paths: shared.chain(live).collect(),
            cap_bytes: input.cap_bytes,
        }
    }

    /// Report a breach proven by measured bytes even if another target was unreadable.
    pub(super) fn breaches(&self, samples: &BTreeMap<PathBuf, (u64, u64)>) -> Vec<String> {
        let mut devices = BTreeMap::<u64, (u64, Vec<Value>)>::new();
        for (path, &(device, bytes)) in samples {
            if !self.contains(path) {
                continue;
            }
            let (known, targets) = devices.entry(device).or_default();
            *known = known.saturating_add(bytes);
            targets.push(json!({
                "path": crate::disk_hygiene::display_path(path),
                "bytes": bytes,
                "over_cap": bytes > self.cap_bytes
            }));
        }

        devices
            .into_iter()
            .filter(|(_, (known, _))| *known > self.cap_bytes)
            .map(|(device, (known, targets))| {
                let row = json!({
                    "device": device,
                    "known_bytes": known,
                    "cap_bytes": self.cap_bytes,
                    "targets": targets
                });
                format!("cargo allocation cap {row}")
            })
            .collect()
    }

    /// Whether the sampled directory contributes to the Cargo cap.
    pub(super) fn contains(&self, path: &Path) -> bool {
        self.paths.contains(path)
    }
}
