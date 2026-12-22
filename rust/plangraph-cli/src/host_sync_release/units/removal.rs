//! Removal of retired user units and of the failed state they leave behind.
use super::{query, systemctl, Sys};
use std::{fs, io, path::PathBuf};

/// Disarm and remove retired user definitions. Retirement survives a release rollback.
pub(super) fn remove_retired(sys: &dyn Sys, paths: &[PathBuf]) -> io::Result<()> {
    for path in paths {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| io::Error::other("invalid retired unit path"))?;
        if name.ends_with(".timer") {
            systemctl(sys, &["disable", "--now", name])?;
        } else if matches!(
            query(sys, &["is-active", name])?.1.trim(),
            "active" | "activating" | "reloading" | "deactivating"
        ) {
            systemctl(sys, &["stop", name])?;
        }
        // Cleared while the file exists, so that a run after a failure here finds the unit again.
        // Only a stated unit state allows the removal: a manager that says nothing keeps it.
        match query(sys, &["is-failed", name])?.1.trim() {
            "failed" => systemctl(sys, &["reset-failed", name])?,
            "active" | "reloading" | "inactive" | "activating" | "deactivating" | "maintenance"
            | "unknown" => {}
            _ => {
                return Err(io::Error::other(format!(
                    "systemctl --user is-failed {name} gave no unit state"
                )))
            }
        }
    }
    for path in paths {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(io::Error::other(format!(
                    "remove retired unit {}: {error}",
                    path.display()
                )))
            }
        }
    }
    Ok(())
}

/// Plangraph units whose file is gone (retired or rolled back) that systemd still holds as failed.
/// An unreadable listing is an error: a release cannot then claim that none is left.
pub(super) fn missing_failed(sys: &dyn Sys) -> io::Result<Vec<String>> {
    let args = ["list-units", "--failed", "--plain", "--no-legend"];
    let (success, listing) = query(sys, &args)?;
    if !success {
        return Err(io::Error::other(
            "systemctl --user list-units --failed failed",
        ));
    }
    Ok(listing
        .lines()
        .filter_map(|row| {
            let mut fields = row.split_whitespace();
            let (unit, load) = (fields.next()?, fields.next()?);
            let ours = unit.starts_with("pg-") || unit.starts_with("plangraph-");
            (ours && load == "not-found").then(|| unit.to_owned())
        })
        .collect())
}
