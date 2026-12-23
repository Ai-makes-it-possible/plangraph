//! Scope and key construction for an inbox observation.
use super::Finding;

pub(in crate::oversight) struct Reading<'a> {
    pub host: &'a str,
    pub check: &'a str,
    pub probe: Option<&'a str>,
    pub dedup: &'a str,
    pub to: &'a [String],
    pub now: i64,
    pub period: i64,
    pub clear_after: u32,
}

impl Reading<'_> {
    /// Expand the reading's deduplication template using the signal subject as its reason.
    pub(super) fn key(&self, subject: &str) -> String {
        // A reasonless event keeps the existing key without a trailing separator.
        let template = if subject.is_empty() {
            self.dedup
                .strip_suffix(":<normalized reason>")
                .or_else(|| self.dedup.strip_suffix(":<reason>"))
                .unwrap_or(self.dedup)
        } else {
            self.dedup
        };
        template
            .replace("<host>", self.host)
            .replace("<check>", self.probe.unwrap_or(self.check))
            .replace("<reason>", "<subject>")
            .replace("<normalized reason>", "<subject>")
            .replace("<subject>", subject)
    }

    pub(super) fn applies_to(&self, finding: &Finding) -> bool {
        finding.host == self.host
            && finding.check == self.check
            && finding.probe.as_deref() == self.probe
    }
}
