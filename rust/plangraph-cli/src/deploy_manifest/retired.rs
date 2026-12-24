//! Unit files that host-sync removes from every host.

/// Each timer before its service so cleanup disarms it before stopping the service.
pub(crate) const RETIRED_UNIT_FILES: [&str; 6] = [
    "pg-land-train-tick.timer",
    "pg-land-train-tick.service",
    "plangraph-oversight-check.timer",
    "plangraph-oversight-check.service",
    "plangraph-projector-reconcile.timer",
    "plangraph-projector-reconcile.service",
];

/// Whether a unit file or family name belongs to a retired unit.
pub(crate) fn retired_unit(name: &str) -> bool {
    RETIRED_UNIT_FILES
        .iter()
        .any(|file| *file == name || file.split_once('.').is_some_and(|(stem, _)| stem == name))
}
