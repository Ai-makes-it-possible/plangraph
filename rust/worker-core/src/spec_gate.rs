//! What the spec claim gate and every launch path share about project enforcement.

/// The project that enforces the gate without any Keeper setting (D-7457).
pub const ENFORCED_BY_DEFAULT: &str = "plangraph";

/// Whether `key` (`project:ID`) belongs to a project that enforces without an announced setting.
pub fn enforced_by_default(key: &str) -> bool {
    key.split_once(':')
        .is_some_and(|(project, _)| project == ENFORCED_BY_DEFAULT)
}
