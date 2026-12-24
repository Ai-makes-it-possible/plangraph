//! Require a persisted preview and an explicit host release before deletion.
use pg_worker_core::{disk_hygiene::HygieneReport, run::record_io};
use serde_json::json;
use std::{fs, io, path::Path};

pub(super) const PREVIEW: &str = "disk-hygiene-delete-preview.json";

#[derive(Clone, Copy)]
pub(super) enum ReleasePolicy {
    Host(bool),
    #[cfg(test)]
    Unrestricted,
}

impl ReleasePolicy {
    /// Read the service account's per-host deletion release.
    pub(super) fn configured() -> Self {
        Self::Host(std::env::var_os("PG_DISK_HYGIENE_DELETE").is_some_and(|value| value == "1"))
    }

    /// A new state directory must complete its first pass in preview mode.
    pub(super) fn permits_delete(self, state: &Path) -> io::Result<bool> {
        match self {
            Self::Host(false) => Ok(false),
            Self::Host(true) => match fs::symlink_metadata(state.join(PREVIEW)) {
                Ok(metadata) => Ok(metadata.is_file()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
                Err(error) => Err(error),
            },
            #[cfg(test)]
            Self::Unrestricted => Ok(true),
        }
    }

    /// Publish the preview atomically before allowing any future apply.
    pub(super) fn persist_preview(self, state: &Path, report: &HygieneReport) -> io::Result<()> {
        if matches!(self, Self::Host(_))
            && report.summary.dry_run
            && report.summary.error.is_none()
            && report.process_reader.is_none()
        {
            let (paths, bytes) = report.summary.projected.preview();
            let preview = json!({
                "started_at": report.started_at.as_secs(),
                "would_free_bytes": bytes,
                "paths": paths,
                "budget_exhausted": report.budget_exhausted,
            });
            record_io::atomic_write_private(
                &state.join(PREVIEW),
                &serde_json::to_vec_pretty(&preview)?,
            )?;
        }
        Ok(())
    }
}
