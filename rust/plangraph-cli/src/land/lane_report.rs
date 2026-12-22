//! What a sweep says on stderr when it ends with exit code 2: the deletions the remote confirmed
//! come first, because a caller such as settlement shows only the first line.
use std::path::Path;

#[derive(Default)]
pub(super) struct Report {
    restore: Vec<String>,
    probe_error: Option<String>,
}

/// One shell word, whatever a ref name holds.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

impl Report {
    /// Note a confirmed deletion with the command that brings the branch back.
    pub fn deleted(&mut self, repo: &Path, remote: &str, reference: &str, sha: &str) {
        self.restore.push(format!(
            "{reference} {sha} (git -C {} push {} {})",
            quoted(&repo.display().to_string()),
            quoted(remote),
            quoted(&format!("refs/plangraph/restore/{sha}:{reference}")),
        ));
    }

    /// Held back, so that it cannot take the first line from a restore.
    pub fn probe_failed(&mut self, error: String) {
        self.probe_error = Some(error);
    }

    /// Call once, before the reason of a failed run is written.
    pub fn write(&self, exit_two: bool) {
        if exit_two && !self.restore.is_empty() {
            eprintln!("restore: {}", self.restore.join("; "));
        }
        if let Some(error) = &self.probe_error {
            eprintln!("lane-cleanup: probe reconciliation failed: {error}");
        }
    }
}
