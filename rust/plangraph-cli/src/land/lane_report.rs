//! What a sweep says on stderr. When it ends with exit code 2 after the remote confirmed a
//! deletion, the cause and the restore facts share the first line, because a caller such as
//! settlement shows only that one.
use std::path::{Path, PathBuf};

const GUIDE: &str = "see docs/lane-lifetime.md \"Restore and retry\"";

#[derive(Default)]
pub(super) struct Report {
    deleted: Vec<String>,
    record: PathBuf,
    probe_error: Option<String>,
}

impl Report {
    /// Note a confirmed deletion and the restore record that holds it.
    pub fn deleted(&mut self, record: &Path, reference: &str, sha: &str) {
        self.record = record.into();
        self.deleted.push(format!("{reference} at {sha}"));
    }

    /// Held back, so that it cannot take the first line from the cause of a failed run.
    pub fn probe_failed(&mut self, error: String) {
        self.probe_error = Some(error);
    }

    /// Write the run's error lines and return its exit code.
    pub fn finish(self, result: Result<i32, String>) -> i32 {
        let probe = self
            .probe_error
            .map(|error| format!("probe reconciliation failed: {error}"));
        let (code, cause, after) = match result {
            Err(error) => (2, Some(error), probe),
            Ok(2) => (2, probe, None),
            Ok(code) => (code, None, probe),
        };
        if let Some(cause) = cause {
            // A line break in the path is escaped: the line stays one and still names the file.
            let record = self.record.display().to_string();
            let record = record.replace('\n', "\\n").replace('\r', "\\r");
            let facts = if code == 2 && !self.deleted.is_empty() {
                format!(
                    "; deleted {}, restore record {record}, {GUIDE}",
                    self.deleted.join(", ")
                )
            } else {
                String::new()
            };
            let cause = cause.replace(['\n', '\r'], " ");
            eprintln!("lane-cleanup: {cause}{facts}");
        }
        if let Some(after) = after {
            eprintln!("lane-cleanup: {after}");
        }
        code
    }
}
