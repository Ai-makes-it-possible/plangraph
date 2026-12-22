//! What one pass did with the candidates it found, as the report's one line.

#[derive(Clone, Copy, Debug, Default)]
pub struct Coverage {
    pub found: usize,
    pub checked: usize,
    pub kept_by_time: usize,
    /// Removed, or in a dry run what would be.
    pub removed: usize,
}

impl Coverage {
    /// Candidates found, checked, kept by time and removed, and the discovery roots left.
    pub(super) fn line(self, dry_run: bool, roots_left: usize) -> String {
        let verb = if dry_run { "would_remove" } else { "removed" };
        format!(
            "candidates found={} checked={} kept_by_time={} {verb}={} roots_left={roots_left}",
            self.found, self.checked, self.kept_by_time, self.removed
        )
    }
}
