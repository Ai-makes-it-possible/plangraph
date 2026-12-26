use super::{generate, ProjectionError, OVERFLOW, PS};
use serde_json::Value;
use std::{fs, path::Path};

/// List projection differences and optionally publish each changed file atomically.
pub fn sync(
    registry: &Value,
    directory: &Path,
    write: bool,
) -> Result<Vec<&'static str>, ProjectionError> {
    let mut registry = registry.clone();
    if let Some(home) = std::env::home_dir() {
        let failures = crate::hosts::apply_placement_profiles(&mut registry, &home)
            .map_err(ProjectionError::Profile)?;
        if let Some(error) = failures.into_values().next() {
            return Err(ProjectionError::Profile(error));
        }
    }
    let generated = generate(&registry)?;
    let mut changed = Vec::new();
    for name in [PS, OVERFLOW] {
        let path = directory.join(name);
        let current = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        if current.as_ref() == Some(&generated[name]) {
            continue;
        }
        changed.push(name);
        if write {
            let text = format!("{:#}\n", generated[name]);
            crate::run::record_io::atomic_write_private(&path, text.as_bytes())
                .map_err(|error| ProjectionError::Write { file: name, error })?;
        }
    }
    Ok(changed)
}
