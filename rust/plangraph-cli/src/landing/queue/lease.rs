//! Plan merge lease changes under the existing Keeper transaction.

use super::{decide, owner, Encoded, Request, DAY, OWNER_PREFIX, STATE_PREFIX};
use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::LazyLock;

#[derive(Deserialize)]
struct LockRow(String, u64, String, u64);

#[derive(Deserialize)]
pub(super) struct Acquire {
    repo: String,
    body: Value,
    role: String,
    principal: String,
    now: u64,
    rows: Vec<LockRow>,
}

/// Plan both writes against the adapter's live transaction and return typed refusals.
pub(super) fn acquire(request: Acquire) -> Result<Value, (&'static str, String)> {
    let validation = |msg: &str| ("validation", msg.to_owned());
    if request.repo.starts_with(STATE_PREFIX) {
        return Err(validation("merge lock repository uses a reserved prefix"));
    }
    let body = request
        .body
        .as_object()
        .ok_or_else(|| validation("lock_acquire body must be an object"))?;
    let unknown: Vec<_> = body
        .keys()
        .filter(|key| !matches!(key.as_str(), "owner" | "ttl_s"))
        .collect();
    if !unknown.is_empty() {
        return Err(validation(&format!(
            "unknown lock_acquire fields: {unknown:?}"
        )));
    }
    let ttl = body
        .get("ttl_s")
        .and_then(Value::as_u64)
        .filter(|ttl| (1..=DAY).contains(ttl))
        .ok_or_else(|| validation("ttl_s must be an integer in 1..86400"))?;
    if request.body["owner"].is_null() {
        return Err(validation("owner is required"));
    }
    let wire = request.body["owner"]
        .as_str()
        .filter(|wire| !wire.trim().is_empty())
        .ok_or_else(|| validation("owner must be a non-empty string"))?;
    let (nonce, ticket) = if wire.starts_with(OWNER_PREFIX) {
        let encoded = steward_owner(wire, matches!(request.role.as_str(), "router" | "system"))?;
        (encoded.owner, Some(encoded.ticket))
    } else {
        if wire.chars().count() > 256 {
            return Err(validation("owner exceeds 256 characters"));
        }
        if let Some(message) = credential_refusal(wire) {
            return Err(("validation", message));
        }
        (wire.to_owned(), None)
    };
    let owner = format!(
        "{}:{nonce}",
        request.principal.replace('%', "%25").replace(':', "%3A")
    );
    if owner.chars().count() > 512 {
        return Err(validation(
            "owner (with the principal prefix) exceeds 512 characters",
        ));
    }
    let queue_repo = format!("{STATE_PREFIX}{}", request.repo);
    let active = request.rows.iter().find(|row| row.0 == request.repo);
    let queued = request.rows.iter().find(|row| row.0 == queue_repo);
    let held = active.is_some_and(|row| !row.2.is_empty() && row.3 > request.now);
    let same_owner = held && active.is_some_and(|row| row.2 == owner);
    let has_ticket = ticket.is_some();
    let mut writes = Vec::new();
    if has_ticket || queued.is_some() {
        let gate = decide(Request {
            repo: request.repo.clone(),
            state: queued.map_or(Value::Null, |row| json!(row.2)),
            now: request.now,
            ttl,
            held,
            same_owner,
            ticket,
        })
        .map_err(|_| validation("invalid merge queue state"))?;
        writes.push((queue_repo, 0, gate["state"].to_string(), 0));
        if !gate["waiting"].is_null() {
            if !has_ticket {
                return Err(("conflict", "merge lock has a queued ready batch".into()));
            }
            return Ok(lease_write(writes, json!({"waiting":gate["waiting"]})));
        }
    }
    if held && !same_owner {
        return Err((
            "conflict",
            "merge lock for repo is held by another owner".into(),
        ));
    }
    let token = active.map_or(1, |row| row.1 + u64::from(!same_owner));
    let result = json!({"token":token,"owner":owner});
    writes.push((request.repo, token, owner, request.now + ttl));
    Ok(lease_write(writes, result))
}

/// Keep legacy owner validation and the credential diagnostics safe to audit.
fn credential_refusal(wire: &str) -> Option<String> {
    static WORD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)credential|password|passwd|pwd|login").unwrap());
    static SHAPE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\p{L}\p{N}_]+/[\p{L}\p{N}_]{6,}").unwrap());
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\s,;]+").unwrap());
    static PATH: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}_./-]+\.[A-Za-z0-9]{1,5}$").unwrap());
    let offset = |index| wire[..index].chars().count();
    let hit = SHAPE.find_iter(wire).find(|shape| {
        let near = WORD.find_iter(wire).any(|word| {
            offset(word.start()) <= offset(shape.end()) + 120
                && offset(shape.start()) <= offset(word.end()) + 120
        });
        near && !TOKEN.find_iter(wire).any(|token| {
            if token.start() > shape.start() || token.end() < shape.end() {
                return false;
            }
            let token = token
                .as_str()
                .trim_start_matches(['"', '\'', '`', '(', ')', '[', ']', '{', '}', '<', '>'])
                .trim_end_matches([
                    '"', '\'', '`', '(', ')', '[', ']', '{', '}', '<', '>', '.', ',', ';', ':',
                ]);
            token.matches('/').count() >= 2 && PATH.is_match(token)
        })
    })?;
    let prefix: String = hit.as_str().chars().take(2).collect();
    let (start, end) = (offset(hit.start()), offset(hit.end()));
    Some(format!(
        "owner looks like it contains a credential at chars {start}-{end} ({prefix}*** (len {})) ; remove it",
        end - start
    ))
}

pub(super) fn steward_owner(wire: &str, steward: bool) -> Result<Encoded, (&'static str, String)> {
    if !steward {
        return Err((
            "forbidden",
            "only a landing steward may submit a ready ticket".into(),
        ));
    }
    owner(wire).map_err(|_| ("validation", "invalid merge queue ticket".into()))
}

/// Apply both rows in one statement under the Keeper adapter's existing write lock.
fn lease_write(rows: Vec<(String, u64, String, u64)>, result: Value) -> Value {
    let values = if rows.len() == 1 {
        "(?,?,?,?)"
    } else {
        "(?,?,?,?),(?,?,?,?)"
    };
    let sql = format!("INSERT INTO merge_locks(repo,token,owner,expires_at) VALUES{values} \
        ON CONFLICT(repo) DO UPDATE SET token=excluded.token,owner=excluded.owner,expires_at=excluded.expires_at \
        RETURNING CAST(? AS TEXT)");
    let mut parameters: Vec<_> = rows
        .into_iter()
        .flat_map(|(repo, token, owner, expiry)| {
            [json!(repo), json!(token), json!(owner), json!(expiry)]
        })
        .collect();
    parameters.push(json!(result.to_string()));
    json!({"statement":[sql, parameters]})
}
