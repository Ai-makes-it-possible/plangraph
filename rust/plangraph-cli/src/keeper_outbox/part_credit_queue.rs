//! Maintain independent per-item deliveries and settled replies.
use super::{Queue, Request, VERB};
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
            let body = serde_json::to_value(request)?;
            if let Some(entry) = existing.get(&id) {
                if entry.verb != VERB || entry.body != body {
                    return Err(io::Error::other(
                        "reconciliation identity already has different evidence",
                    ));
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
