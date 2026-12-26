use super::clock::timestamp;
use super::config::valid_id;
use super::finding::{Ack, Finding, Signal, State};
use std::collections::{BTreeMap, BTreeSet};

mod handover;
mod reading;
mod store;
pub(super) use reading::Reading;
pub(super) use store::{entries, private_dirs, read_json, required_entries, write_json, Store};

pub(super) const FLOOD_LIMIT: usize = 20;
const REOPEN_SECONDS: i64 = 7 * 86_400;
const UNACKED_SECONDS: i64 = 86_400;

#[derive(Default)]
pub(super) struct Inbox {
    findings: BTreeMap<String, Finding>,
    new_findings: usize,
}

#[derive(Default)]
pub(super) struct Changes {
    pub urgent: Vec<Finding>,
    pub dropped: usize,
}

impl Inbox {
    /// Check whether this host owns the finding ID.
    pub fn contains(&self, id: &str) -> bool {
        self.findings.contains_key(id)
    }

    pub fn observe(&mut self, reading: &Reading<'_>, signals: Vec<Signal>) -> Changes {
        self.observe_with_coverage(reading, signals, true)
    }

    /// Publish proven signals while leaving absent signals untouched on incomplete reads.
    pub fn observe_with_coverage(
        &mut self,
        reading: &Reading<'_>,
        signals: Vec<Signal>,
        complete: bool,
    ) -> Changes {
        self.observe_with_known_absences(reading, signals, complete, &[])
    }

    /// Also allow individual independently observed conditions to clear on an incomplete pass.
    pub(super) fn observe_with_known_absences(
        &mut self,
        reading: &Reading<'_>,
        signals: Vec<Signal>,
        complete: bool,
        known_absent: &[&str],
    ) -> Changes {
        let observed_keys: Vec<_> = known_absent
            .iter()
            .map(|subject| reading.key(subject))
            .collect();
        let mut changes = Changes::default();
        let mut active = BTreeSet::new();
        for signal in signals {
            let key = signal
                .key
                .clone()
                .unwrap_or_else(|| reading.key(&signal.subject));
            if active.insert(key.clone()) {
                self.fire(reading, key, signal, &mut changes);
            }
        }
        let now = timestamp(reading.now);
        for finding in self.findings.values_mut() {
            if finding.is_open()
                && reading.applies_to(finding)
                && !active.contains(&finding.key)
                && (complete || observed_keys.contains(&finding.key))
            {
                finding.passes = finding.passes.saturating_add(1);
                if finding.still_due() {
                    finding.say_recovered();
                }
                if !finding.awaits_receipt(reading.now) && finding.passes >= reading.clear_after {
                    finding.cleared_at = Some(now);
                    finding.state = State::Cleared;
                }
                finding.touch();
            }
        }
        changes
    }

    fn fire(&mut self, reading: &Reading<'_>, key: String, signal: Signal, changes: &mut Changes) {
        let now = timestamp(reading.now);
        let matching = self
            .findings
            .values_mut()
            .filter(|f| f.key == key && reading.applies_to(f))
            .max_by_key(|f| (f.is_open(), f.last_seen));
        let reusable = matching.filter(|f| {
            f.is_open()
                || f.cleared_at.is_some_and(|at| {
                    let age = reading.now.saturating_sub(at.timestamp());
                    (0..=REOPEN_SECONDS).contains(&age)
                })
        });
        if let Some(finding) = reusable {
            let previous = finding.severity;
            let reopened = !finding.is_open();
            if reopened {
                if self.new_findings >= FLOOD_LIMIT {
                    changes.dropped += 1;
                    return;
                }
                self.new_findings += 1;
                finding.reopened = finding.reopened.saturating_add(1);
                finding.cleared_at = None;
                finding.ack = None;
                finding.state = State::Open;
                finding.opened_at = reading.now;
                finding.age_escalated = false;
                finding.severity = previous.raise();
            }
            if finding.to.as_slice() != reading.to {
                finding.to = reading.to.to_vec();
            }
            finding.last_seen = now;
            finding.count = signal
                .window_count
                .unwrap_or_else(|| finding.count.saturating_add(1));
            finding.passes = 0;
            finding.summary = signal.summary;
            finding.evidence = signal.evidence;
            finding.severity = finding.severity.max(signal.severity);
            if finding.ack.is_none()
                && !finding.age_escalated
                && reading.period > 0
                && reading.now.saturating_sub(finding.opened_at)
                    >= reading.period.saturating_mul(36)
            {
                finding.age_escalated = true;
                finding.severity = finding.severity.raise();
            }
            finding.touch();
            if finding.pushes(previous, reopened, signal.remind, reading.now) {
                changes.urgent.push(finding.clone());
            }
            return;
        }
        if self.new_findings >= FLOOD_LIMIT && reading.check != "oversight.flood" {
            changes.dropped += 1;
            return;
        }
        self.new_findings += 1;
        let remind = signal.remind;
        let mut finding = Finding::new(
            reading.check,
            key,
            reading.host,
            reading.to,
            reading.now,
            signal,
        );
        finding.probe = reading.probe.map(str::to_owned);
        if finding.pushes(finding.severity, true, remind, reading.now) {
            changes.urgent.push(finding.clone());
        }
        self.findings.insert(finding.id.clone(), finding);
    }

    /// Use the current policy for existing rows, including lines held across an upgrade.
    pub(super) fn refresh_policy(&mut self, checks: &[super::config::Check], now: i64) {
        let retired = super::config::RETIRED_ALPHA;
        for finding in self.findings.values_mut() {
            let check = finding.check.as_str();
            let retired = retired.contains(&check)
                || (check == "oversight.blind"
                    && finding
                        .probe
                        .as_deref()
                        .is_some_and(|id| retired.contains(&id)));
            let recipients = checks
                .iter()
                .find(|row| row.id == check)
                .map(|row| row.to.clone())
                .or_else(|| {
                    (retired
                        || super::release::owns_finding(check)
                            && finding.to.iter().any(|role| role == "attended-impl"))
                    .then(|| vec!["overseer".into()])
                });
            if let Some(to) = recipients.filter(|to| *to != finding.to) {
                finding.to = to;
                finding.touch();
            }
            if retired && finding.is_open() {
                finding.state = State::Cleared;
                finding.cleared_at = Some(timestamp(now));
                finding.owed = false;
                finding.touch();
            }
        }
    }

    pub fn list(&self, role: &str, now: i64) -> Vec<&Finding> {
        let mut findings: Vec<_> = self
            .findings
            .values()
            .filter(|f| {
                f.to.iter().any(|target| target == role)
                    && (f.is_open() || f.ack.as_ref().is_none_or(|ack| ack.fix_commit.is_none()))
            })
            .collect();
        findings.sort_by_key(|f| {
            let priority = match (f.cleared_at, f.ack.as_ref(), f.reopened) {
                (Some(at), None, _) if now.saturating_sub(at.timestamp()) >= UNACKED_SECONDS => 0,
                (None, _, 1..) => 1,
                (None, _, 0) => 2,
                _ => 3,
            };
            (
                priority,
                std::cmp::Reverse(f.severity),
                f.first_seen,
                f.id.as_str(),
            )
        });
        findings
    }

    pub fn ack(
        &mut self,
        id: &str,
        role: &str,
        now: i64,
        item: Option<&str>,
        lesson: Option<&str>,
        fix: Option<&str>,
    ) -> Result<(), String> {
        let finding = self.findings.get_mut(id).ok_or("finding not found")?;
        if !finding.to.iter().any(|target| target == role) {
            return Err("finding is addressed to another role".into());
        }
        if fix.is_some() && finding.is_open() {
            return Err("the check must clear before recording its fix".into());
        }
        if let Some(fix) = fix {
            if fix.len() != 40 || !fix.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err("fix needs a 40-character commit sha".into());
            }
        }
        let prior = finding.ack.as_ref();
        finding.ack = Some(Ack {
            by: role.into(),
            at: timestamp(now),
            item: item
                .or_else(|| prior.map(|ack| ack.item.as_str()))
                .filter(|item| !item.trim().is_empty())
                .ok_or("ack needs --item")?
                .into(),
            lesson: lesson
                .map(str::to_owned)
                .or_else(|| prior.and_then(|ack| ack.lesson.clone())),
            fix_commit: fix
                .map(str::to_owned)
                .or_else(|| prior.and_then(|ack| ack.fix_commit.clone())),
        });
        finding.touch();
        Ok(())
    }
}
