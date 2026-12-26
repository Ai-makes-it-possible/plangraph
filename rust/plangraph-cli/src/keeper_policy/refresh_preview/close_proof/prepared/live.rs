//! Match local install answers to the independently observed release activation.
use super::*;
use crate::{close_proof::LiveEvidence, host_sync::release};
use chrono::Utc;
use pg_worker_core::run::chain_record::Answer;

impl Catalog {
    pub(super) fn live(
        &self,
        p: &mut Prepared,
        key: &str,
        landing: (&str, &str, u64, u64),
        source: &Source<'_>,
    ) -> Result<(), String> {
        let (repository, merge, merged_at, watch) = landing;
        let local = self.local.as_deref();
        let now = u64::try_from(Utc::now().timestamp_millis()).unwrap_or_default();
        for host in &p.proofs.required_installs {
            let Some(Some(receipt)) = self.receipts.get(host) else {
                continue;
            };
            let Some(revision) = receipt["revision"]
                .as_str()
                .filter(|sha| object_id(sha) && source.contains(merge, sha))
            else {
                continue;
            };
            if local != Some(host) {
                // A remote install journal is accepted only after the owning daemon has fetched it.
                p.details
                    .push(format!("authenticated activation and journal on {host}"));
                continue;
            }
            let Some(identity) = release::acceptance_receipt(repository, host, receipt) else {
                continue;
            };
            p.proofs.current_installs.insert(host.clone());
            let plan = p.plan.as_ref().ok().and_then(Option::as_ref);
            let digest = plan.map(Acceptance::digest);
            let has_live = plan.is_some_and(|plan| !plan.live_on(key, host).is_empty());
            if let Some(install) = &p.install {
                if !same_batch(
                    &p.landing.as_ref().ok_or("landing is missing")?.common,
                    &install.common,
                ) {
                    return Err("install journal belongs to another landing".into());
                }
                if let Some(entry) = install.step.entries.iter().find(|entry| {
                    entry.key == key
                        && entry.computer == *host
                        && entry.activation == identity.id
                        && entry.revision == revision
                        && entry.merge_commit == merge
                        && entry.activated_at_ms == identity.activated_at_ms
                        && Some(entry.acceptance_digest.as_str()) == digest
                }) {
                    p.failed |= entry
                        .answers
                        .values()
                        .any(|answer| answer.latest.answer == Answer::Failed);
                    if let Some(start) = entry
                        .watch_start_ms
                        .filter(|_| entry.watch_end_ms.is_none())
                    {
                        if let Some(until) = DateTime::from_timestamp_millis(
                            start.saturating_add(watch * 1000) as i64,
                        ) {
                            p.details
                                .push(format!("watch on {host} until {}", until.to_rfc3339()));
                        }
                    } else if entry.watch_end_ms.is_none() {
                        p.details.push(format!("initial checks on {host}"));
                    }
                    p.proofs.live.push(LiveEvidence {
                        receipt_computer: host.clone(),
                        receipt_activation: identity.id.clone(),
                        receipt_revision: revision.into(),
                        merge_commit: merge.into(),
                        merged_at_ms: merged_at,
                        observed_at_ms: now,
                        watch_secs: watch,
                        incident_during_watch: false,
                        install: entry.clone(),
                    });
                } else if has_live {
                    p.details
                        .push(format!("current activation checks on {host}"));
                }
            } else if has_live {
                p.details.push(format!("initial checks on {host}"));
            }
            p.receipt = Some(identity);
        }
        Ok(())
    }
}
