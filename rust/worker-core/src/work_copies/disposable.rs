//! Checkout ownership for producers that keep a disposable clone alive in-process.

use super::{create, observe, reap::delete_clone, remove, CopyState, Owner};
use crate::work_disks::checkout_tempdir;
use std::{io, path::Path};
use tempfile::TempDir;

pub struct Disposable {
    directory: Option<TempDir>,
    registered: bool,
}

impl Disposable {
    /// Allocate a clone directory under the configured project root and register its Git checkout.
    pub fn create(
        repo: &Path,
        owner: Owner<'_>,
        prefix: &str,
        operation: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<Self> {
        let directory = checkout_tempdir(repo, owner.kind, prefix)?;
        let result = create(repo, directory.path(), owner, || {
            operation(directory.path())
        });
        if let Err(error) = result {
            if directory.path().join(".git").symlink_metadata().is_ok() {
                let _ = delete(&directory.keep());
            } else {
                directory.close()?;
            }
            return Err(error);
        }
        Ok(Self {
            directory: Some(directory),
            registered: true,
        })
    }

    /// Create an unregistered checkout for previews and isolated fixtures.
    pub fn temporary(
        prefix: &str,
        operation: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<Self> {
        let directory = tempfile::Builder::new().prefix(prefix).tempdir()?;
        operation(directory.path())?;
        Ok(Self {
            directory: Some(directory),
            registered: false,
        })
    }

    /// Access the allocated directory while its producer still owns it.
    pub fn path(&self) -> &Path {
        self.directory
            .as_ref()
            .expect("disposable directory is owned")
            .path()
    }

    /// Delete a disposable clone and return any filesystem or registry error to its owner.
    pub fn close(mut self) -> io::Result<()> {
        let directory = self
            .directory
            .take()
            .expect("disposable directory is owned");
        if self.registered {
            delete(&directory.keep())
        } else {
            directory.close()
        }
    }

    /// Preserve the checkout and its live row when a child process still owns it.
    pub fn retain(mut self) {
        let _ = self
            .directory
            .take()
            .expect("disposable directory is owned")
            .keep();
    }
}

impl Drop for Disposable {
    fn drop(&mut self) {
        let Some(directory) = self.directory.take() else {
            return;
        };
        if !self.registered {
            return;
        }
        // Once retained, a failed authorization or deletion leaves the checkout for inspection.
        let path = directory.keep();
        if let Err(error) = delete(&path) {
            eprintln!("work-copy cleanup {}: {error}", path.display());
        }
    }
}

/// Keep an interrupted checkout available to reconciliation until deletion has succeeded.
fn delete(path: &Path) -> io::Result<()> {
    observe(path, CopyState::Ended)?;
    remove(path, || delete_clone(path))
}
