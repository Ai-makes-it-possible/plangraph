//! Publish derived fleet settings without duplicating the state directory.
use super::*;

/// List projection differences and optionally publish each changed file atomically.
pub fn sync(
    registry: &Value,
    directory: &Path,
    write: bool,
) -> Result<Vec<&'static str>, ProjectionError> {
    let mut generated = generate(registry)?;
    for row in generated[PS]["hosts"]
        .as_array_mut()
        .expect("generated ps routes")
    {
        row.as_object_mut()
            .expect("generated ps route")
            .remove("state_dir");
    }
    for row in generated[OVERFLOW]["hosts"]
        .as_object_mut()
        .expect("generated overflow routes")
        .values_mut()
    {
        row.as_object_mut()
            .expect("generated overflow route")
            .remove("state_dir");
    }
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

/// Print projection changes in the same format as the fleet-sync command.
pub fn report(changed: &[&str], mut out: impl Write) -> io::Result<()> {
    write!(out, "{} files differ", changed.len())?;
    if !changed.is_empty() {
        write!(out, ": {}", changed.join(", "))?;
    }
    writeln!(out)
}

#[cfg(test)]
#[path = "host_projection_tests.rs"]
mod tests;
