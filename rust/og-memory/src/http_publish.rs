//! Two conditional writes; the second stores the receipt of the first.
use super::{recall, Http, Request};
use crate::{
    io::{Error, Receipt, Saved},
    Envelope, Validated,
};
use serde_json::{json, Value};

const RECORD: &str = "query rememberMemory($project: String, $kind: String, $slug: String,
 $content: String, $version: I32, $sourceType: String, $sourcePath: String,
 $sourceHash: String, $actor: String, $relationsJson: String) {
 insert MemoryRecord { project: $project, kind: $kind, slug: $slug, content: $content,
 version: $version, sourceType: $sourceType, sourcePath: $sourcePath,
 sourceHash: $sourceHash, actor: $actor, relationsJson: $relationsJson }
}";
const STATE: &str = "query saveMemoryState($project: String, $kind: String, $slug: String,
 $receiptJson: String, $superseded: Bool) {
 insert MemorySavedState { project: $project, kind: $kind, slug: $slug,
 receiptJson: $receiptJson, superseded: $superseded }
}";

fn receipt(response: &Value) -> Result<(&str, String), Error> {
    let value = &response["commit"];
    let id = value["graph_commit_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Unknown)?;
    if !value["created_at"].is_number() || !value["graph_manifest_version"].is_number() {
        return Err(Error::Unknown);
    }
    Ok((id, value.to_string()))
}

/// The receipt of an insert that changed nothing names the commit the record was
/// verified at. A no-op has no commit of its own, so the two numbers are 0.
fn unchanged_receipt(commit: &str) -> String {
    json!({"graph_commit_id":commit,"created_at":0,"graph_manifest_version":0,
        "record_unchanged":true})
    .to_string()
}

#[cfg(all(test, unix))]
#[path = "http_supersede_tests.rs"]
mod supersede_tests;
#[cfg(all(test, unix))]
#[path = "http_publish_tests.rs"]
mod tests;

impl Http {
    pub(super) fn publish(&mut self, fact: &Validated, expected: &str) -> Result<Receipt, Error> {
        let e = fact.envelope();
        let params = json!({"project":e.project,"kind":e.kind,"slug":e.slug,
            "content":e.content,"version":e.version,"sourceType":e.source.r#type,
            "sourcePath":e.source.path,"sourceHash":e.source.hash,"actor":e.actor,
            "relationsJson":serde_json::to_string(&e.relations).map_err(|_| Error::Unverified)?});
        let publication = self.mutate_step(
            "write-record",
            &Request {
                query: RECORD,
                params: &params,
            },
            expected,
        )?;
        let partial = |commit: &str, cause| Error::PartialPublication {
            commit: commit.into(),
            cause: Box::new(cause),
        };
        let (commit, saved_receipt) = if publication.get("commit") == Some(&Value::Null) {
            // A no-op: finish only what the read-back proves is already there.
            if !self.record_is(e, &params, expected)? {
                self.note("write-record", "commit-null");
                return Err(Error::Unknown);
            }
            let kept = self.stored_receipt(e, &params, expected)?;
            (
                expected,
                kept.unwrap_or_else(|| unchanged_receipt(expected)),
            )
        } else {
            let (commit, saved_receipt) = receipt(&publication)
                .inspect_err(|_| self.note_receipt("write-record", &publication))?;
            if !self
                .record_is(e, &params, commit)
                .map_err(|cause| partial(commit, cause))?
            {
                self.note("verify-record", "record differs");
                return Err(partial(commit, Error::Unverified));
            }
            (commit, saved_receipt)
        };
        let receipt = crate::io::marked(recall::bind_to(&saved_receipt, e), fact);
        self.save_state(e, commit, &receipt)
            .map_err(|cause| partial(commit, cause))
    }

    /// Whether the record at `commit` is the one written, without requiring its
    /// not-yet-written state. An error is a check that could not be made.
    fn record_is(&self, e: &Envelope, params: &Value, commit: &str) -> Result<bool, Error> {
        let records = self.post_snapshot("verify-record", recall::RECORDS, &e.project, commit)?;
        let matches: Vec<_> = self
            .pinned_rows("verify-record", &records, commit)?
            .iter()
            .filter(|r| r["project"] == e.project && r["kind"] == e.kind && r["slug"] == e.slug)
            .collect();
        let written = params.as_object().ok_or(Error::Unverified)?;
        Ok(matches.len() == 1
            && written
                .iter()
                .all(|(key, value)| matches[0].get(key) == Some(value)))
    }

    /// The receipt this record's state already holds, kept only when the record
    /// at the commit it names is exactly this one, not an earlier version.
    fn stored_receipt(
        &self,
        e: &Envelope,
        params: &Value,
        commit: &str,
    ) -> Result<Option<String>, Error> {
        let states = self.post_snapshot("verify-record", recall::STATES, &e.project, commit)?;
        let Some(state) = self
            .pinned_rows("verify-record", &states, commit)?
            .iter()
            .find(|s| s["project"] == e.project && s["kind"] == e.kind && s["slug"] == e.slug)
        else {
            return Ok(None);
        };
        let (receipt, _) = recall::stored_state(state).map_err(|why| {
            self.note("verify-record", why);
            Error::Unverified
        })?;
        let published: Value = serde_json::from_str(&receipt).map_err(|_| Error::Unverified)?;
        let published = published["graph_commit_id"]
            .as_str()
            .ok_or(Error::Unverified)?;
        Ok(self.record_is(e, params, published)?.then_some(receipt))
    }

    /// Write the record's saved state at the commit it was verified at, and read it back.
    fn save_state(
        &mut self,
        e: &Envelope,
        verified_at: &str,
        saved_receipt: &str,
    ) -> Result<Receipt, Error> {
        let state = self.mutate_step(
            "write-state",
            &Request {
                query: STATE,
                params: json!({
            "project":e.project,"kind":e.kind,"slug":e.slug,
            "receiptJson":saved_receipt,"superseded":false}),
            },
            verified_at,
        )?;
        let (state_commit, _) =
            receipt(&state).inspect_err(|_| self.note_receipt("write-state", &state))?;
        let snapshot = self.read_at(&e.project, state_commit)?;
        let saved = snapshot
            .facts
            .iter()
            .find(|f| f.envelope.kind == e.kind && f.envelope.slug == e.slug)
            .ok_or(Error::Unverified)
            .inspect_err(|_| self.note("verify-saved", "fact absent"))?;
        let saved_envelope =
            serde_json::to_value(&saved.envelope).map_err(|_| Error::Unverified)?;
        let written_envelope = serde_json::to_value(e).map_err(|_| Error::Unverified)?;
        if saved.superseded
            || saved.receipt.0 != saved_receipt
            || saved_envelope != written_envelope
        {
            self.note("verify-saved", "fact differs");
            return Err(Error::Unverified);
        }
        Ok(Receipt(saved_receipt.into()))
    }

    /// Conditional state write: keeps the record and its receipt, sets the flag.
    /// A record without a confirmed receipt gets one in the same write, naming the
    /// commit it was read at.
    pub(super) fn supersede(&mut self, fact: &Saved, expected: &str) -> Result<(), Error> {
        let e = &fact.envelope;
        let flagged = if fact.unfinished() {
            recall::bind_to(&unchanged_receipt(expected), e)
        } else {
            fact.receipt.0.clone()
        };
        let state = self.mutate_step(
            "write-flag",
            &Request {
                query: STATE,
                params: json!({
            "project":e.project,"kind":e.kind,"slug":e.slug,
            "receiptJson":flagged,"superseded":true}),
            },
            expected,
        )?;
        let (commit, _) =
            receipt(&state).inspect_err(|_| self.note_receipt("write-flag", &state))?;
        let snapshot = self.read_at(&e.project, commit)?;
        match snapshot
            .facts
            .iter()
            .find(|f| f.envelope.kind == e.kind && f.envelope.slug == e.slug)
        {
            Some(saved) if saved.superseded && saved.receipt.0 == flagged => Ok(()),
            _ => {
                self.note("verify-flag", "state differs");
                Err(Error::Unverified)
            }
        }
    }

    /// Only an explicit `commit: null` is a no-op; an absent field is no receipt.
    fn note_receipt(&self, step: &str, response: &Value) {
        let class = if response.get("commit") == Some(&Value::Null) {
            "commit-null"
        } else {
            "no-receipt"
        };
        self.note(step, class);
    }
}
