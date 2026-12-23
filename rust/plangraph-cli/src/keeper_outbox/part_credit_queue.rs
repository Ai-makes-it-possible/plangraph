//! Maintain independent per-item deliveries and settled replies.
use super::{Family, Queue, Request, VERB};
use crate::keeper_outbox::Entry;
use serde_json::Value;
use std::io;

impl Queue {
    /// Detect any conflict before writing requests for this bundle.
    pub(super) fn enqueue_parts(&self, requests: Vec<Request>) -> io::Result<Vec<String>> {
        let _lock = crate::atomic::lock(&self.root.join("entries"))?;
        let existing: std::collections::BTreeMap<_, _> = self
            .all_entries()?
            .into_iter()
            .map(|(_, entry)| (entry.id.clone(), entry))
            .collect();
        let mut ids = Vec::new();
        let mut needed = Vec::new();
        for request in requests {
            let id = request.receipt_id();
            let body = serde_json::to_value(&request)?;
            if let Some(entry) = existing.get(&id) {
                if entry.verb != VERB || !same_content(&entry.body, &request) {
                    return Err(io::Error::other(format!(
                        "reconciliation identity already has different evidence: {id} queued {} \
                         and now offered {}",
                        evidence(&entry.body),
                        evidence(&body)
                    )));
                }
            } else {
                needed.push(Entry {
                    id: id.clone(),
                    verb: VERB.into(),
                    body,
                    legacy: false,
                    idempotency_key: None,
                    outcome: None,
                    resolved_by: None,
                });
            }
            ids.push(id);
        }
        let base = self.next_sequence()?;
        for (offset, entry) in needed.into_iter().enumerate() {
            let sequence = base
                .checked_add(offset as u64)
                .ok_or_else(|| io::Error::other("sequence exhausted"))?;
            self.write_next(&entry, sequence)?;
        }
        Ok(ids)
    }

    /// Deliver or read back one identity without imposing dependencies on other items.
    pub(super) fn deliver_part(
        &self,
        id: &str,
        send: impl FnOnce(&Entry) -> io::Result<Value>,
    ) -> io::Result<Value> {
        let _sender = crate::atomic::lock(&self.root.join("sender"))?;
        let (path, mut entry) = {
            let _entries = crate::atomic::lock(&self.root.join("entries"))?;
            self.all_entries()?
                .into_iter()
                .find(|(_, entry)| entry.id == id)
                .ok_or_else(|| io::Error::other("queued part identity missing"))?
        };
        if entry.outcome.is_none() {
            entry.outcome = {
                let response = send(&entry)?;
                if response["id"] != entry.id || !response["result"].is_string() {
                    return Err(io::Error::other("part outcome identity mismatch"));
                }
                Some(response)
            };
        }
        self.acknowledge(&path, &entry)?;
        entry
            .outcome
            .ok_or_else(|| io::Error::other("part receipt missing"))
    }
}

/// The same findings and source runs keep the queued request and its receipt, also when a later
/// coverage rule or another item's vote gave the publication other membership and roster digests.
/// A queued block also stays when a spare that ended later only added blocking families or runs.
fn same_content(queued: &Value, next: &Request) -> bool {
    serde_json::from_value::<Request>(queued.clone()).is_ok_and(|queued| {
        let grown = |row: &Family| {
            next.families.iter().any(|later| {
                *later == *row
                    || (later.family == row.family
                        && later.source_run_ids.len() > row.source_run_ids.len()
                        && row
                            .source_run_ids
                            .iter()
                            .all(|run| later.source_run_ids.contains(run))
                        && row.findings.iter().all(|f| later.findings.contains(f)))
            })
        };
        queued.manifest_digest == next.manifest_digest
            && (queued.families == next.families
                || (queued.negative() && next.negative() && queued.families.iter().all(grown)))
    })
}

/// Name one side of a conflict by its manifest, findings and source runs.
fn evidence(body: &Value) -> String {
    let families: Vec<_> = body["families"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            format!(
                "{} {} findings {} runs {}",
                row["family"], row["verdict"], row["findings_digest"], row["source_run_ids"]
            )
        })
        .collect();
    format!(
        "[manifest {}; {}]",
        body["manifest_digest"],
        families.join("; ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Prepare distinct exact scopes through the same queue-writing entry point.
    fn request(key: &str) -> Request {
        Request {
            version: 1,
            key: key.into(),
            epoch: 1,
            round: 1,
            head: "a".repeat(40),
            manifest_digest: "b".repeat(64),
            roster_digest: "c".repeat(64),
            membership_digest: "d".repeat(64),
            families: Vec::new(),
        }
    }

    /// The same content keeps its receipt; other findings or source runs are a named conflict.
    #[test]
    fn part_credit_queue_refuses_other_evidence_under_a_settled_identity() {
        use crate::keeper_outbox::part_credit::Verdict;
        let family = |run: &str, digest: &str| Family {
            family: "muse".into(),
            verdict: Verdict::RequestChanges,
            findings: Vec::new(),
            findings_digest: digest.repeat(64),
            delivery_id: "f".repeat(64),
            source_run_ids: vec![run.into()],
            source_proofs: Vec::new(),
        };
        let root = tempfile::tempdir().unwrap();
        let queue = Queue::open_bound(&root.path().join("part"), "test").unwrap();
        let mut block = request("demo:BLOCKED");
        block.families = vec![family("run-first", "e")];
        let ids = queue.enqueue_parts(vec![block.clone()]).unwrap();
        let receipt = json!({"id":ids[0],"result":"ok","reply":{"key":"demo:BLOCKED"}});
        let settle = |_: &Entry| Ok(receipt.clone());
        assert_eq!(queue.deliver_part(&ids[0], settle).unwrap(), receipt);

        let mut same = block.clone();
        same.roster_digest = "1".repeat(64);
        same.membership_digest = "2".repeat(64);
        assert_eq!(queue.enqueue_parts(vec![same]).unwrap(), ids);
        let again = queue.deliver_part(&ids[0], |_| panic!("settled item redelivered"));
        assert_eq!(again.unwrap(), receipt);

        // A spare that ends later adds a blocking family or a run. The queued block stays.
        let mut grown = block.clone();
        let mut other_family = family("run-spare", "e");
        other_family.family = "subq".into();
        grown.families[0]
            .source_run_ids
            .push("run-spare-hedge".into());
        grown.families.push(other_family);
        assert_eq!(queue.enqueue_parts(vec![grown]).unwrap(), ids);

        for other in [family("run-later", "e"), family("run-first", "9")] {
            let mut changed = block.clone();
            changed.families = vec![other.clone()];
            let error = queue.enqueue_parts(vec![changed]).unwrap_err().to_string();
            for named in [
                "run-first",
                &other.source_run_ids[0],
                &other.findings_digest,
            ] {
                assert!(error.contains(named), "{named}: {error}");
            }
        }
    }

    /// A pending refusal cannot block another item or change a settled reply on replay.
    #[test]
    fn part_credit_queue_isolates_pending_items_and_preflights_conflicts() {
        let root = tempfile::tempdir().unwrap();
        let queue = Queue::open_bound(&root.path().join("part"), "test").unwrap();
        let first = request("demo:FIRST");
        let second = request("demo:SECOND");
        let ids = queue
            .enqueue_parts(vec![first.clone(), second.clone()])
            .unwrap();
        assert!(queue
            .deliver_part(&ids[0], |_| Err(io::Error::other("retry")))
            .is_err());
        let accepted = json!({"id":ids[1],"result":"ok","reply":{"key":"demo:SECOND"}});
        assert_eq!(
            queue
                .deliver_part(&ids[1], |_| Ok(accepted.clone()))
                .unwrap(),
            accepted
        );
        assert_eq!(
            queue
                .deliver_part(&ids[1], |_| panic!("settled item redelivered"))
                .unwrap(),
            accepted
        );

        let mut conflict = first;
        conflict.manifest_digest = "e".repeat(64);
        let third = request("demo:THIRD");
        assert!(queue.enqueue_parts(vec![third.clone(), conflict]).is_err());
        assert!(queue
            .deliver_part(&third.receipt_id(), |_| panic!(
                "conflicting bundle wrote a row"
            ))
            .is_err());
    }
}
