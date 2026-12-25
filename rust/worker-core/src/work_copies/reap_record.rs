//! Recovery of removals that were done and never recorded in the work-copy registry.

use super::{CopyState, Registry, WorkCopy};
use std::{io, path::Path};

/// An ended checkout that is gone while the directory that held it still stands: its removal
/// was done and not recorded. A drive that is not mounted has no such directory.
pub(super) fn removal_unrecorded(row: &WorkCopy) -> bool {
    row.present
        && matches!(row.state, CopyState::Ended | CopyState::Merged)
        && row
            .path
            .symlink_metadata()
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        && row.path.parent().is_some_and(Path::is_dir)
}

/// Record the removals that a process stopped between the delete and its commit left out.
pub(super) fn record_removals(registry: &mut Registry, host: &str) -> io::Result<()> {
    let rows = registry.local_copies(host)?;
    record_each(&rows, |path| {
        // Asked again under the lock: a new checkout can stand at the path by now.
        registry.reap_ended(host, path, |fresh| {
            removal_unrecorded(fresh).then_some(()).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "a checkout stands there again")
            })
        })
    })
}

/// Run the locked registry update `record` for every unrecorded removal in `rows`.
fn record_each(
    rows: &[WorkCopy],
    mut record: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    for row in rows.iter().filter(|row| removal_unrecorded(row)) {
        match record(&row.path) {
            // The row changed before the lock: its new holder keeps it.
            Err(error) if error.kind() == io::ErrorKind::NotFound => eprintln!(
                "work-copy removal of {} not recorded: {error}",
                row.path.display()
            ),
            other => other?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_disks::CheckoutKind;

    /// A failing registry update is the error of the recovery; a row taken over is not.
    #[test]
    fn a_failed_registry_update_is_the_error_of_the_recovery() {
        let drive = tempfile::tempdir().unwrap();
        let gone = WorkCopy {
            host: "fixture".into(),
            project: "sample".into(),
            path: drive.path().join("checkout"),
            repository: None,
            kind: CheckoutKind::Review,
            run_id: None,
            item_keys: Vec::new(),
            head: None,
            creation_head: None,
            state: CopyState::Ended,
            size_bytes: 0,
            last_use: 0,
            present: true,
        };
        let rows = [gone];
        let error = record_each(&rows, |_| Err(io::Error::other("registry down"))).unwrap_err();
        assert_eq!(error.to_string(), "registry down");
        record_each(&rows, |_| Err(io::ErrorKind::NotFound.into())).unwrap();
    }
}
