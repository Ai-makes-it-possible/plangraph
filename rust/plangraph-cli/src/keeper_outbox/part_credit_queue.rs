//! Maintain independent per-item deliveries and settled replies.
use super::{digest, Family, Queue, Request, Verdict, VERB};
use crate::keeper_outbox::Entry;
use serde_json::Value;
use std::{collections::BTreeSet, io};

impl Request {
    /// The identity under which a later publication is recorded beside the block of `receipt_id`.
    pub(crate) fn addition_id(&self) -> io::Result<String> {
        let rows = digest(&serde_json::to_vec(&self.families)?);
        Ok(format!("{}:{rows}", self.receipt_id()))
    }

    /// Whether this publication keeps every row of `block` and blocks with a run it does not name.
    pub(crate) fn adds_to(&self, block: &Request) -> bool {
        let kept = |row: &Family| {
            self.families.iter().any(|later| {
                later == row
                    || (later.family == row.family
                        && later.source_run_ids.len() > row.source_run_ids.len()
                        && row
                            .source_run_ids
                            .iter()
                            .all(|run| later.source_run_ids.contains(run))
                        && row.findings.iter().all(|f| later.findings.contains(f)))
            })
        };
        block.negative()
            && self.receipt_id() == block.receipt_id()
            && self.manifest_digest == block.manifest_digest
            && block.families.iter().all(kept)
            && !self.blocking_runs().is_subset(&block.blocking_runs())
    }

    fn blocking_runs(&self) -> BTreeSet<&String> {
        self.families
            .iter()
            .filter(|family| family.verdict != Verdict::Pass)
            .flat_map(|family| &family.source_run_ids)
            .collect()
    }
}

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
            let mut id = request.receipt_id();
            let body = serde_json::to_value(&request)?;
            if let Some(entry) = existing.get(&id) {
                let queued = serde_json::from_value::<Request>(entry.body.clone())
                    .ok()
                    .filter(|_| entry.verb == VERB);
                if queued.as_ref().is_some_and(|q| same_content(q, &request)) {
                    ids.push(id);
                    continue;
                }
                if !queued.is_some_and(|block| request.adds_to(&block)) {
                    return Err(io::Error::other(format!(
                        "reconciliation identity already has different evidence: {id} queued {} \
                         and now offered {}",
                        evidence(&entry.body),
                        evidence(&body)
                    )));
                }
                // The block is delivered first; the addition follows under its own identity.
                ids.push(id);
                id = request.addition_id()?;
                if existing.contains_key(&id) {
                    ids.push(id);
                    continue;
                }
            }
            needed.push(Entry {
                id: id.clone(),
                verb: VERB.into(),
                body,
                legacy: false,
                idempotency_key: None,
                outcome: None,
                resolved_by: None,
            });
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
        let (path, mut entry, block_pending) = {
            let _entries = crate::atomic::lock(&self.root.join("entries"))?;
            let entries = self.all_entries()?;
            let (path, entry) = entries
                .iter()
                .find(|(_, entry)| entry.id == id)
                .ok_or_else(|| io::Error::other("queued part identity missing"))?;
            let block = serde_json::from_value::<Request>(entry.body.clone())?.receipt_id();
            let pending = entry.id != block
                && entries
                    .iter()
                    .any(|(_, other)| other.id == block && other.outcome.is_none());
            (path.clone(), entry.clone(), pending)
        };
        if block_pending {
            return Err(io::Error::other("the block this adds to is still pending"));
        }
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
fn same_content(queued: &Request, next: &Request) -> bool {
    queued.manifest_digest == next.manifest_digest && queued.families == next.families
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

    /// A spare that blocks after the block reaches the Keeper once, and so does the block.
    #[test]
    fn part_credit_queue_sends_a_later_dissent_once_beside_the_block() {
        use crate::keeper_outbox::part_credit::{Finding, Severity, Verdict};
        let family = |name: &str, run: &str, line: u64| Family {
            family: name.into(),
            verdict: Verdict::RequestChanges,
            findings: vec![Finding {
                severity: Severity::High,
                path: "one.rs".into(),
                line,
                description: "dissent".into(),
            }],
            findings_digest: line.to_string().repeat(64),
            delivery_id: "f".repeat(64),
            source_run_ids: vec![run.into()],
            source_proofs: Vec::new(),
        };
        let root = tempfile::tempdir().unwrap();
        let queue = Queue::open_bound(&root.path().join("part"), "test").unwrap();
        let mut block = request("demo:BLOCKED");
        block.families = vec![family("muse", "run-first", 1)];
        let mut later = block.clone();
        later.families.push(family("subq", "run-spare", 2));
        later.roster_digest = "1".repeat(64);

        let sent = std::cell::RefCell::new(Vec::new());
        let deliver = |id: &str| {
            queue.deliver_part(id, |entry| {
                sent.borrow_mut().push(entry.body.clone());
                Ok(json!({"id":entry.id,"result":"ok"}))
            })
        };
        let first = queue.enqueue_parts(vec![block.clone()]).unwrap();
        let ids = queue.enqueue_parts(vec![later.clone()]).unwrap();
        assert_eq!(ids.len(), 2, "{ids:?}");
        assert_eq!(ids[0], first[0]);
        // The addition waits for a block that has not reached the Keeper.
        assert!(deliver(&ids[1]).is_err());
        for _replay in 0..2 {
            assert_eq!(queue.enqueue_parts(vec![later.clone()]).unwrap(), ids);
            let mut other_roster = later.clone();
            other_roster.roster_digest = "2".repeat(64);
            assert_eq!(queue.enqueue_parts(vec![other_roster]).unwrap(), ids);
            for id in &ids {
                deliver(id).unwrap();
            }
        }
        assert_eq!(
            *sent.borrow(),
            [json!(block), json!(later)],
            "each publication is sent once"
        );
        assert_eq!(queue.enqueue_parts(vec![block]).unwrap(), first);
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
