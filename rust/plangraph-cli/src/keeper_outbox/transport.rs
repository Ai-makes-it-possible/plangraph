use super::{Entry, Queue};
use pg_worker_core::review_split::RUN_BOUND_REVIEW_HOLDER;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io;
use std::path::PathBuf;
use std::time::Duration;

pub fn run(args: &[String]) -> i32 {
    match execute(args) {
        Ok(value) => {
            println!("{value}");
            0
        }
        Err(error) => {
            eprintln!("keeper outbox: {error}");
            4
        }
    }
}

fn execute(args: &[String]) -> io::Result<Value> {
    if let Some((command, arguments)) = args.split_first() {
        match command.as_str() {
            "part-credit" => return super::part_credit::execute(arguments),
            "part-credit-context" => return super::part_credit::context(arguments),
            _ => {}
        }
    }
    if let [command, id, decision] = args {
        if command == "resolve" {
            let path = std::env::var_os("PG_OUTBOX")
                .ok_or_else(|| io::Error::other("resolution requires the run's PG_OUTBOX"))?;
            Queue::open(&PathBuf::from(path))?.resolve(id, decision)?;
            return Ok(json!({"id": id, "decision": decision}));
        }
    }
    let (url, verb) = match args {
        [command, url, verb] if command == "write" => (url, Some(verb.as_str())),
        [command, url] if command == "replay" => (url, None),
        _ => return Err(io::Error::other("invalid outbox command")),
    };
    let token_file = std::env::var_os("PG_TOKEN_FILE")
        .ok_or_else(|| io::Error::other("PG_TOKEN_FILE is not set"))?;
    let token = std::fs::read_to_string(token_file)?;
    let fingerprint = format!("{:x}", Sha256::digest(token.trim()));
    let queue = Queue::open_bound(&queue_path(&fingerprint)?, &fingerprint)?;
    let transport = Transport::new(url, token.trim());
    let prepare = |entry: &Entry| transport.bind_submit(&queue, entry);
    let send = |entry: &Entry| transport.send(entry);
    let Some(verb) = verb else {
        return queue.drain(None, prepare, send).map(Value::Array);
    };
    if !matches!(verb, "heartbeat" | "add_evidence" | "submit") {
        return Err(io::Error::other("unsupported keeper write"));
    }
    let mut body: Value = serde_json::from_reader(io::stdin().lock())?;
    if verb == "submit" && body.get("source_round").is_none() {
        if let Ok(source) = std::env::var("PG_SOURCE_ROUND") {
            let round = source
                .parse::<u64>()
                .map_err(|_| io::Error::other("invalid PG_SOURCE_ROUND"))?;
            body["source_round"] = json!(round);
        }
    }
    let id = queue.enqueue(verb, body)?;
    let mut results = queue
        .drain(Some(&id), prepare, send)
        .map_err(|error| io::Error::other(format!("{verb} queued ({id}): {error}")))?;
    results
        .pop()
        .ok_or_else(|| io::Error::other(format!("{verb} queued ({id})")))
}

pub(super) fn queue_path(fingerprint: &str) -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("PG_OUTBOX").filter(|path| !path.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .ok_or_else(|| io::Error::other("no local state directory"))?;
    Ok(state.join("plangraph/outbox").join(fingerprint))
}

impl Queue {
    fn source_round(&self, key: &str, epoch: &Value) -> io::Result<Option<u64>> {
        let _entries = crate::atomic::lock(&self.root.join("entries"))?;
        Ok(super::read_entries(&self.done)?
            .iter()
            .rev()
            .find_map(|(_, entry)| {
                if entry.legacy || entry.body["key"] != key || &entry.body["epoch"] != epoch {
                    return None;
                }
                entry.body["source_round"].as_u64().or_else(|| {
                    entry
                        .outcome
                        .as_ref()?
                        .get("reply")?
                        .get("source_round")?
                        .as_u64()
                })
            }))
    }
}

pub(super) struct Transport<'a> {
    agent: ureq::Agent,
    url: &'a str,
    authorization: String,
}

impl<'a> Transport<'a> {
    pub(super) fn new(url: &'a str, token: &str) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .max_redirects(0)
            .http_status_as_error(false)
            .build();
        Self {
            agent: ureq::Agent::new_with_config(config),
            url: url.trim_end_matches('/'),
            authorization: format!("Bearer {token}"),
        }
    }

    fn bind_submit(&self, queue: &Queue, entry: &Entry) -> io::Result<Option<Value>> {
        if entry.verb != "submit" || entry.body.get("source_round").is_some() {
            return Ok(None);
        }
        let key = entry.body["key"]
            .as_str()
            .ok_or_else(|| io::Error::other("submit requires a key"))?;
        let epoch = &entry.body["epoch"];
        let round = match queue.source_round(key, epoch)? {
            Some(round) => round,
            None => {
                let context = self.context(key)?;
                if &context["epoch"] != epoch {
                    return Err(io::Error::other("keeper claim epoch changed before submit"));
                }
                context["source_round"]
                    .as_u64()
                    .ok_or_else(|| io::Error::other("keeper did not supply a source round"))?
            }
        };
        let mut body = entry.body.clone();
        body["source_round"] = json!(round);
        Ok(Some(body))
    }

    fn send(&self, entry: &Entry) -> io::Result<Value> {
        let mut response = self
            .agent
            .post(format!("{}/v1/write_receipt", self.url))
            .header("Authorization", &self.authorization)
            .send_json(entry)
            .map_err(http_error)?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            return response.body_mut().read_json().map_err(http_error);
        }
        if !entry.legacy && matches!(status, 400 | 401 | 403 | 409) {
            let refusal: Value = response.body_mut().read_json().map_err(http_error)?;
            if let Some(code) = refusal["error"].as_str() {
                return Ok(json!({"id": entry.id, "result": code, "msg": refusal["msg"]}));
            }
        }
        Err(io::Error::other(format!("keeper HTTP {status}")))
    }

    /// Keep the exact queued request pending until the protected receipt matches.
    pub(super) fn send_part(&self, entry: &Entry) -> io::Result<Value> {
        use super::part_credit::{Request, VERB};
        if entry.legacy || entry.verb != VERB {
            return Err(io::Error::other("invalid part reconciliation queue entry"));
        }
        let request: Request = serde_json::from_value(entry.body.clone())?;
        request.validate()?;
        if entry.id != request.receipt_id() {
            return Err(io::Error::other(
                "part reconciliation queue identity mismatch",
            ));
        }
        let mut response = self
            .agent
            .post(format!("{}/v1/{VERB}", self.url))
            .header("Authorization", &self.authorization)
            .send_json(&entry.body)
            .map_err(http_error)?;
        let status = response.status().as_u16();
        if status != 200 {
            if matches!(status, 400 | 401 | 403 | 404 | 409) {
                let refusal: Value = response.body_mut().read_json().map_err(http_error)?;
                if let Some(code) = part_refusal(status, &refusal) {
                    return Ok(
                        json!({"id":entry.id,"result":"refused","code":code,"msg":refusal["msg"]}),
                    );
                }
            }
            return Err(io::Error::other(format!("keeper HTTP {status}")));
        }
        let receipt: Value = response.body_mut().read_json().map_err(http_error)?;
        request.check_receipt(&receipt)?;
        Ok(json!({"id":entry.id,"result":"ok","reply":receipt}))
    }

    /// Read the admission binding or carry Keeper's authorization refusal to the supervisor.
    pub(super) fn part_context(&self, key: &str) -> io::Result<Value> {
        let mut response = self
            .agent
            .post(format!("{}/v1/part_review_context", self.url))
            .header("Authorization", &self.authorization)
            .send_json(json!({"key":key}))
            .map_err(http_error)?;
        match response.status().as_u16() {
            200 => response.body_mut().read_json().map_err(http_error),
            403 => {
                let refusal: Value = response.body_mut().read_json().unwrap_or(Value::Null);
                Err(part_context_forbidden(&refusal))
            }
            status => Err(io::Error::other(format!("keeper HTTP {status}"))),
        }
    }

    fn context(&self, key: &str) -> io::Result<Value> {
        let mut response = self
            .agent
            .get(format!("{}/v1/write_context", self.url))
            .query("key", key)
            .header("Authorization", &self.authorization)
            .call()
            .map_err(http_error)?;
        if !response.status().is_success() {
            return Err(io::Error::other(format!(
                "keeper HTTP {}",
                response.status()
            )));
        }
        response.body_mut().read_json().map_err(http_error)
    }
}

/// Forward only Keeper's stable holder reason across the outbox subprocess boundary.
fn part_context_forbidden(refusal: &Value) -> io::Error {
    let reason = refusal["msg"]
        .as_str()
        .and_then(|message| message.split_once(": "))
        .map(|(reason, _)| reason);
    let detail = if refusal["error"] == "forbidden" && reason == Some(RUN_BOUND_REVIEW_HOLDER) {
        RUN_BOUND_REVIEW_HOLDER
    } else {
        "keeper HTTP 403"
    };
    io::Error::new(io::ErrorKind::PermissionDenied, detail)
}

/// A route missing during deployment is retryable, while an absent item is terminal.
fn part_refusal(status: u16, refusal: &Value) -> Option<&str> {
    let code = refusal["error"].as_str()?;
    let message = refusal["msg"].as_str();
    if status == 404 {
        return (code == "not_found" && message.is_some_and(|msg| msg.starts_with("no item ")))
            .then_some(code);
    }
    (code != "unavailable" && !message.is_some_and(|msg| msg.starts_with("protected ")))
        .then_some(code)
}

fn http_error(error: ureq::Error) -> io::Error {
    match error {
        ureq::Error::StatusCode(status) => io::Error::other(format!("keeper HTTP {status}")),
        _ => io::Error::other("keeper transport did not return a receipt"),
    }
}

#[cfg(test)]
mod part_refusal_tests {
    use super::*;

    /// Preserve only the exact holder reason on the context command boundary.
    #[test]
    fn part_context_distinguishes_the_run_bound_holder() {
        for (refusal, expected) in [
            (
                json!({"error":"forbidden","msg":format!("{RUN_BOUND_REVIEW_HOLDER}: any diagnostic")}),
                RUN_BOUND_REVIEW_HOLDER,
            ),
            (
                json!({"error":"forbidden","msg":"dispatcher is outside the requested project"}),
                "keeper HTTP 403",
            ),
            (
                json!({"error":"unknown","msg":format!("{RUN_BOUND_REVIEW_HOLDER}: anything")}),
                "keeper HTTP 403",
            ),
            (Value::Null, "keeper HTTP 403"),
        ] {
            assert_eq!(part_context_forbidden(&refusal).to_string(), expected);
        }
    }

    /// An endpoint rollout must not settle an otherwise deliverable queue entry.
    #[test]
    fn part_refusals_keep_missing_routes_retryable() {
        assert_eq!(
            part_refusal(
                404,
                &json!({"error":"not_found","msg":"no route POST /part_review_reconcile"})
            ),
            None
        );
        assert_eq!(
            part_refusal(
                404,
                &json!({"error":"not_found","msg":"no item 'demo:ONE'"})
            ),
            Some("not_found")
        );
        assert_eq!(
            part_refusal(
                409,
                &json!({"error":"conflict","msg":"protected proof is missing"})
            ),
            None
        );
        assert_eq!(
            part_refusal(409, &json!({"error":"conflict","msg":"stale review round"})),
            Some("conflict")
        );
        assert_eq!(
            part_refusal(409, &json!({"error":"conflict"})),
            Some("conflict")
        );
        assert_eq!(
            part_refusal(403, &json!({"error":"forbidden","msg":false})),
            Some("forbidden")
        );
        assert_eq!(part_refusal(404, &json!({"error":"not_found"})), None);
    }
}
