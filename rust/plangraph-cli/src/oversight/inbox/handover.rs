//! Which urgent lines are due, and the receipts that end that.
use super::{Finding, Inbox};

impl Inbox {
    /// Mark the lines a sending run takes up: each stays due until its receipt.
    pub fn owe(&mut self, lines: &[Finding]) {
        for line in lines {
            if let Some(finding) = self.findings.get_mut(&line.id) {
                finding.owed = true;
                finding.touch();
            }
        }
    }

    /// Whether the line of a finding may still be sent: not once it closed or was acknowledged.
    pub fn wants(&self, id: &str) -> bool {
        let found = self.findings.get(id);
        found.is_none_or(|finding| finding.is_open() && finding.ack.is_none())
    }

    /// The due lines of `host` that `taken` does not hold: of an earlier run that did not hand
    /// them over, also for a condition that is gone since.
    pub fn still_owed(&self, host: &str, taken: &[Finding]) -> Vec<Finding> {
        let due = self
            .findings
            .values()
            .filter(|finding| finding.is_open() && finding.still_due() && finding.host == host);
        due.filter(|finding| !taken.iter().any(|line| line.id == finding.id))
            .cloned()
            .collect()
    }

    /// Record a line as handed over, unless its finding closed or opened anew since. A newer
    /// reminder time than the line's own is kept. A line whose summary or severity the finding
    /// no longer has leaves it due.
    pub fn handed_over(&mut self, line: &Finding) {
        let same = |f: &&mut Finding| f.is_open() && f.opened_at == line.opened_at;
        if let Some(finding) = self.findings.get_mut(&line.id).filter(same) {
            if finding.summary == line.summary && finding.severity == line.severity {
                finding.owed = false;
            }
            if line
                .unsent
                .is_some_and(|sent| sent.newer_than(finding.told))
            {
                finding.told = line.unsent;
            }
            finding.touch();
        }
    }
}
