//! Admit one review seat at the keeper and deliver its saved verdict.
//! The keeper has two tokens in this exchange: the route's own token admits the seat
//! before it starts, and the reviewer token of the serving family binds and posts.
use super::{http_error, Entry, Queue, Transport};
use pg_worker_core::{lane_delete::valid_sha, offline_seat::is_canonical_family};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path};

/// The saved decision in the run directory; the spawner writes it before any delivery.
const DECISION: &str = "seat-verdict.json";
const QUEUE: &str = "seat-verdict.outbox";

/// `keeper-outbox seat-admit URL KEY HEAD RUN`: admit one seat for the current review round.
/// `skipped` says why no verdict can count for the item now.
pub(super) fn admit(args: &[String]) -> io::Result<Value> {
    let [url, key, head, run] = args else {
        return Err(io::Error::other(
            "usage: keeper-outbox seat-admit URL KEY HEAD RUN",
        ));
    };
    if !valid_sha(head) {
        return Err(io::Error::other("seat admission needs a full head commit"));
    }
    let token = fs::read_to_string(
        std::env::var_os("PG_TOKEN_FILE")
            .ok_or_else(|| io::Error::other("PG_TOKEN_FILE is not set"))?,
    )?;
    let transport = Transport::new(url, token.trim());
    let Some(item) = transport.seat_item(key)? else {
        return Ok(json!({"skipped":"the Keeper has no such item"}));
    };
    if let Some(state) = item["state"].as_str().filter(|state| *state != "in_review") {
        return Ok(json!({"skipped":format!("the item is {state}, not in review")}));
    }
    if item["key"] != key.as_str() || !item["epoch"].is_u64() || !item["round"].is_u64() {
        return Err(io::Error::other("keeper returned no review round"));
    }
    let binding = json!({"key":key,"epoch":item["epoch"],"round":item["round"],
        "head":head,"seat_run":run});
    let (status, reply) = transport.seat_post("admit_seat_verdict", &binding)?;
    if status != 200 {
        return Err(io::Error::other(format!(
            "keeper refused the seat admission ({status}): {} {}",
            reply["error"].as_str().unwrap_or("unknown"),
            reply["msg"].as_str().unwrap_or_default()
        )));
    }
    if reply != binding {
        return Err(io::Error::other(
            "keeper did not acknowledge the exact seat admission",
        ));
    }
    Ok(binding)
}

/// `keeper-outbox seat-verdict URL RUNDIR TOKENDIR`: bind and post the saved decision.
/// Success prints the receipt, or the refusal that ends this delivery. An error leaves
/// the decision pending, and the same request is sent again later.
pub(super) fn deliver(args: &[String]) -> io::Result<Value> {
    let [url, run_dir, token_dir] = args else {
        return Err(io::Error::other(
            "usage: keeper-outbox seat-verdict URL RUNDIR TOKENDIR",
        ));
    };
    let run_dir = Path::new(run_dir);
    // One descriptor is checked and read: other processes can write the run directory.
    let saved = crate::keeper_outbox::part_credit::bounded(&run_dir.join(DECISION), 64 * 1024)?;
    let decision: Value = serde_json::from_slice(&saved)?;
    let (Some(family), Some(ok), Some(reason)) = (
        decision["family"]
            .as_str()
            .filter(|family| is_canonical_family(family)),
        decision["ok"].as_bool(),
        decision["reason"].as_str(),
    ) else {
        return Err(io::Error::other("the saved seat decision holds no vote"));
    };
    let binding = &decision["binding"];
    if !binding["key"].is_string() || !binding["seat_run"].is_string() {
        return Err(io::Error::other("the saved seat decision has no admission"));
    }
    let token = fs::read_to_string(Path::new(token_dir).join(format!("reviewer-{family}.token")))?;
    let body = json!({"key":binding["key"],"ok":ok,"reason":reason,"binding":binding});
    // One admission has one receipt, so a repeat after a lost reply reads the same receipt.
    let id = format!("{:x}", Sha256::digest(serde_json::to_vec(binding)?))[..32].to_owned();
    let queue = Queue::open(&run_dir.join(QUEUE))?;
    keep(&queue, &id, body.clone())?;
    let transport = Transport::new(url, token.trim());
    // Other processes can write the run directory: send this request and no other.
    let send = |entry: &Entry| {
        if entry.id != id || entry.verb != "verdict" || entry.body != body {
            return Err(io::Error::other("the seat outbox holds a foreign request"));
        }
        transport.send_seat(entry)
    };
    queue
        .drain(Some(&id), |_| Ok(None), send)?
        .pop()
        .ok_or_else(|| io::Error::other("seat verdict is still queued"))
}

/// Queue the exact request once; a different request for the same admission is refused.
fn keep(queue: &Queue, id: &str, body: Value) -> io::Result<()> {
    let _entries = crate::atomic::lock(&queue.root.join("entries"))?;
    if let Some((_, entry)) = queue
        .all_entries()?
        .into_iter()
        .find(|(_, entry)| entry.id == id)
    {
        return if entry.body == body {
            Ok(())
        } else {
            Err(io::Error::other(
                "another verdict is already queued for this seat",
            ))
        };
    }
    let entry = Entry {
        id: id.to_owned(),
        verb: "verdict".to_owned(),
        body,
        legacy: false,
        idempotency_key: None,
        outcome: None,
        resolved_by: None,
    };
    queue.write_next(&entry, queue.next_sequence()?)
}

impl Transport<'_> {
    /// Read the item's state, claim epoch and review round; `None` when there is no item.
    fn seat_item(&self, key: &str) -> io::Result<Option<Value>> {
        let mut response = self
            .agent
            .get(format!("{}/v1/show", self.url))
            .query("key", key)
            .query("fmt", "json")
            .header("Authorization", &self.authorization)
            .call()
            .map_err(http_error)?;
        let status = response.status().as_u16();
        if status == 404 {
            // Only the Keeper's own answer; a wrong address also gives 404.
            let refusal: Value = response.body_mut().read_json().map_err(http_error)?;
            if refusal["msg"]
                .as_str()
                .is_some_and(|msg| msg.starts_with("no item "))
            {
                return Ok(None);
            }
        }
        if status != 200 {
            return Err(io::Error::other(format!("keeper HTTP {status}")));
        }
        response
            .body_mut()
            .read_json()
            .map(Some)
            .map_err(http_error)
    }

    fn seat_post(&self, route: &str, body: &Value) -> io::Result<(u16, Value)> {
        let mut response = self
            .agent
            .post(format!("{}/v1/{route}", self.url))
            .header("Authorization", &self.authorization)
            .send_json(body)
            .map_err(http_error)?;
        let status = response.status().as_u16();
        let reply = response.body_mut().read_json().map_err(http_error)?;
        Ok((status, reply))
    }

    /// Bind the decision to its admission, then post it under the queued receipt id.
    fn send_seat(&self, entry: &Entry) -> io::Result<Value> {
        let (status, reply) = self.seat_post("bind_seat_verdict", &entry.body)?;
        if matches!(status, 400 | 401 | 403 | 409) && !super::busy(&reply) {
            if let Some(code) = reply["error"].as_str() {
                return Ok(json!({"id":entry.id,"result":code,"msg":reply["msg"]}));
            }
        }
        if status != 200 || reply["binding"] != entry.body["binding"] {
            return Err(io::Error::other(format!("keeper HTTP {status} on bind")));
        }
        self.send(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A saved decision over the size limit is refused before a token is read.
    #[test]
    fn an_oversized_decision_is_not_delivered() {
        let run = tempfile::tempdir().unwrap();
        let decision = json!({"family":"subq","ok":true,"reason":"x".repeat(80 * 1024),
            "binding":{"key":"demo:ONE","seat_run":"run-seat"}});
        fs::write(run.path().join(DECISION), decision.to_string()).unwrap();
        let args = [
            "http://127.0.0.1:1",
            run.path().to_str().unwrap(),
            "no-tokens",
        ]
        .map(str::to_owned);
        let refused = deliver(&args).unwrap_err().to_string();
        assert!(refused.contains("too large"), "{refused}");
    }
}
