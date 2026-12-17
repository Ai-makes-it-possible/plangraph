//! Signed posts and raw sequence reads for an admitted broker address.

use super::{
    advance_cursor,
    endpoint::{env, Environment},
    rows, Failure, Request,
};
use crate::runner::download::{hex, sha256_bytes, valid_hash};
use pg_worker_core::completion_receipt::is_broker_address;
use ring::hmac;
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    io::{self, Read},
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) const POST: &str = "usage: fleet-msg broker-post <msg_id> (canonical text on stdin)";
pub(super) const READ: &str = "usage: fleet-msg broker-read <since>";
const TEXT_MAX: usize = 2000;
const BODY_MAX: usize = 4096;

struct Route {
    address: String,
    host: String,
}

impl Route {
    fn load() -> Result<Self, Failure> {
        let address = required("FLEET_MSG_BROKER_ADDRESS")?;
        if !is_broker_address(&address) {
            return Err(Failure::Refused(
                "invalid reserved completion broker address".into(),
            ));
        }
        let host = required("FLEET_MSG_BROKER_HOST")?;
        Ok(Self { address, host })
    }
}

fn required(name: &str) -> Result<String, Failure> {
    env(name).ok_or_else(|| Failure::Refused(format!("broker transport requires {name}")))
}

pub(super) fn read(environment: &Environment, mut since: i64) -> Result<Value, Failure> {
    let route = Route::load()?;
    let keeper = environment.connect_broker(&route.host)?;
    let response = keeper.request(Request::Messages(vec![("since".into(), since.to_string())]))?;
    for row in rows(&response)? {
        advance_cursor(&mut since, row)?;
    }
    Ok(response)
}

pub(super) fn post(environment: &Environment, id: &str) -> Result<Value, Failure> {
    let route = Route::load()?;
    let principal = required("FLEET_MSG_POST_PRINCIPAL")?;
    let (kid, secret) = environment.signing_key()?;
    let mut text = String::new();
    io::stdin()
        .lock()
        .take((4 * TEXT_MAX + 1) as u64)
        .read_to_string(&mut text)
        .map_err(|_| Failure::Refused("broker text could not be read as UTF-8".into()))?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Failure::Transport("system clock precedes Unix epoch".into()))?
        .as_secs();
    let mut entropy = [0; 16];
    getrandom::fill(&mut entropy)
        .map_err(|_| Failure::Transport("could not generate a fleet bus nonce".into()))?;
    let wire = Wire {
        from: &environment.host,
        to: &route.address,
        ts,
        nonce: &hex(&entropy),
        msg_id: id,
        kid,
        text: &text,
    };
    let payload = wire.payload(&secret)?;
    let keeper = environment.connect_broker(&route.host)?;
    let response = keeper.post_message(payload)?;
    wire.verify_row(&response["row"], &principal)?;
    Ok(response)
}

#[derive(Serialize)]
struct Wire<'a> {
    from: &'a str,
    to: &'a str,
    ts: u64,
    nonce: &'a str,
    msg_id: &'a str,
    kid: &'a str,
    text: &'a str,
}

impl Wire<'_> {
    fn canonical(&self) -> String {
        format!(
            "fleet-bus/2|post|{}|{}|{}|{}|{}|{}|{}",
            self.ts,
            self.nonce,
            self.from,
            self.to,
            self.msg_id,
            self.kid,
            sha256_bytes(self.text.as_bytes())
        )
    }

    fn payload(&self, secret: &[u8]) -> Result<Value, Failure> {
        if self.text.trim().is_empty() || self.text.chars().count() > TEXT_MAX {
            return Err(Failure::Refused(format!(
                "broker text must contain 1 to {TEXT_MAX} characters"
            )));
        }
        if [self.from, self.kid].iter().any(|field| {
            field.is_empty()
                || field.chars().count() > 64
                || field
                    .chars()
                    .any(|c| c == '|' || c.is_whitespace() || c.is_control())
        }) {
            return Err(Failure::Refused("invalid fleet signing identity".into()));
        }

        // Keeper reconstructs the wire object with Python's ensure_ascii and default separators.
        let compact = serde_json::to_string(self).expect("fleet bus fields serialize");
        let wire_len: usize = compact
            .chars()
            .map(|c| if c < '\u{7f}' { 1 } else { c.len_utf16() * 6 })
            .sum::<usize>()
            + 13; // spaces after seven colons and six commas
        if wire_len > BODY_MAX {
            return Err(Failure::Refused(format!(
                "signed broker message exceeds {BODY_MAX} bytes"
            )));
        }
        let sig = sign(secret, &self.canonical());
        Ok(json!({
            "from": self.from,
            "to": self.to,
            "body": {"text": self.text},
            "envelope": {
                "host": self.from, "sig": sig, "nonce": self.nonce,
                "ts": self.ts, "msg_id": self.msg_id, "kid": self.kid,
            },
        }))
    }

    fn verify_row(&self, row: &Value, principal: &str) -> Result<(), Failure> {
        if row["seq"].as_i64().is_none_or(|seq| seq <= 0)
            || !row["hash"].as_str().is_some_and(valid_hash)
        {
            return Err(Failure::Transport(
                "keeper returned no durable broker row receipt".into(),
            ));
        }
        if row["posted_by"] != principal
            || row["msg_id"] != self.msg_id
            || row["from"] != self.from
            || row["to"] != self.to
            || row["body"] != json!({"text": self.text})
        {
            return Err(Failure::Refused(
                "broker read-back conflicts with posted identity or content".into(),
            ));
        }
        Ok(())
    }
}

fn sign(secret: &[u8], canonical: &str) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    hex(hmac::sign(&key, canonical.as_bytes()).as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broker_signing_matches_fleet_bus_vectors() {
        let vectors: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../tests/fleet_bus/vectors/sign.json"
        ))
        .unwrap();
        let mut wire = Wire {
            from: "sender",
            to: "receiver",
            ts: 1_700_000_000,
            nonce: "nonce-1",
            msg_id: "message-1",
            kid: "",
            text: "hello",
        };
        for (name, kid) in [("post-no-kid", ""), ("post-kid", "key-1")] {
            wire.kid = kid;
            let vector = vectors.iter().find(|v| v["name"] == name).unwrap();
            assert_eq!(
                wire.canonical(),
                vector["inputs"]["canonical"].as_str().unwrap()
            );
            let secret = vector["inputs"]["secret"].as_str().unwrap();
            assert_eq!(sign(secret.as_bytes(), &wire.canonical()), vector["expect"]);
        }
    }

    #[test]
    fn broker_post_refuses_deduplicated_row_from_other_principal() {
        let wire = Wire {
            from: "sender",
            to: "completion-broker-receiver",
            ts: 1,
            nonce: "nonce",
            msg_id: "0123456789abcdef0123456789abcdef",
            kid: "key-1",
            text: "hello",
        };
        let mut row = json!({"from": wire.from, "to": wire.to, "msg_id": wire.msg_id,
            "seq": 1, "hash": "a".repeat(64), "posted_by": "trusted", "body": {"text": "hello"}});
        assert_eq!(wire.verify_row(&row, "trusted"), Ok(()));
        row["posted_by"] = json!("other");
        assert!(matches!(
            wire.verify_row(&row, "trusted"),
            Err(Failure::Refused(_))
        ));
    }
}
