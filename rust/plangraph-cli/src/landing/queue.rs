//! FIFO lease admission for exact landing heads.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Read;

const OWNER_PREFIX: &str = "pg-fifo:";
const STATE_PREFIX: &str = "@merge-waits/";
const DAY: u64 = 86_400;

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Identity {
    batch_key: String,
    head: String,
}

impl Identity {
    /// Validate the exact head and the existing journal batch key range.
    fn validate(&self) -> Result<(), String> {
        if self.batch_key.trim().is_empty()
            || self.batch_key.chars().count() > 256
            || self.batch_key.contains(char::is_control)
            || !pg_worker_core::lane_delete::valid_sha(&self.head)
            || self.head.bytes().any(|byte| byte.is_ascii_uppercase())
        {
            return Err("merge queue requires a batch key and a full lowercase head".into());
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
struct Ticket {
    #[serde(flatten)]
    id: Identity,
    ready: bool,
}

#[derive(Deserialize, Serialize)]
struct Arrival {
    #[serde(flatten)]
    id: Identity,
    first_wait: u64,
    expires: u64,
    ready: bool,
}

#[derive(Deserialize, Serialize)]
struct Grant {
    #[serde(flatten)]
    id: Identity,
    first_wait: u64,
    granted: u64,
    wait_s: u64,
}

#[derive(Default, Deserialize, Serialize)]
struct State {
    pending: Vec<Arrival>,
    grants: Vec<Grant>,
}

#[derive(Deserialize)]
struct Request {
    #[serde(default)]
    repo: String,
    state: Value,
    now: u64,
    ttl: u64,
    held: bool,
    same_owner: bool,
    ticket: Option<Ticket>,
}

#[derive(Deserialize)]
struct Report {
    state: Value,
    now: u64,
}

#[derive(Deserialize, Serialize)]
struct Encoded {
    owner: String,
    ticket: Ticket,
}

#[derive(Deserialize)]
struct OwnerRequest {
    wire: String,
    steward: bool,
}

#[derive(Deserialize)]
struct LockRow {
    repo: String,
    token: u64,
    owner: String,
    expires_at: u64,
}

#[derive(Deserialize)]
struct Acquire {
    repo: String,
    wire: String,
    role: String,
    principal: String,
    ttl: Value,
    now: u64,
    rows: Vec<LockRow>,
}

struct Ready {
    repo: String,
    pr: u64,
    checks: Vec<String>,
    id: Identity,
}

#[derive(Deserialize)]
struct SavedBatch {
    repo: String,
    name: String,
    status: String,
    pr: Option<u64>,
    plan: Option<String>,
    head: Option<String>,
}

impl State {
    /// Decode stored JSON text as well as the native wire representation.
    fn decode(value: Value) -> Result<Self, String> {
        match value {
            Value::Null => Ok(Self::default()),
            Value::String(encoded) => serde_json::from_str(&encoded).map_err(|e| e.to_string()),
            other => serde_json::from_value(other).map_err(|e| e.to_string()),
        }
    }

    /// Remove expired tickets and retain one UTC rolling day of grants.
    fn prune(&mut self, now: u64) {
        self.pending.retain(|entry| entry.expires > now);
        self.grants
            .retain(|grant| now.saturating_sub(grant.granted) < DAY);
    }
}

/// Return the replacement queue state and an optional refusal to grant the lease.
fn decide(request: Request) -> Result<Value, String> {
    let Request {
        repo,
        state,
        now,
        ttl,
        held,
        same_owner,
        ticket,
    } = request;
    if repo.starts_with(STATE_PREFIX) || !(1..=86_400).contains(&ttl) {
        return Err("invalid merge queue repository or lease TTL".into());
    }
    let mut state = State::decode(state)?;
    state.prune(now);
    let Some(ticket) = ticket else {
        let waiting = (!same_owner && state.pending.iter().any(|entry| entry.ready))
            .then(|| json!({"position":0,"first_wait":now}));
        return Ok(json!({"state":state,"waiting":waiting}));
    };
    ticket.id.validate()?;
    if same_owner {
        return Ok(json!({"state":state,"waiting":null}));
    }
    state
        .pending
        .retain(|entry| entry.id.batch_key != ticket.id.batch_key || entry.id == ticket.id);
    let expiry = now.saturating_add(ttl);
    let slot = state.pending.iter().position(|entry| entry.id == ticket.id);
    let slot = match slot {
        Some(index) => {
            let entry = &mut state.pending[index];
            entry.expires = expiry;
            entry.ready = ticket.ready;
            index
        }
        None => {
            state.pending.push(Arrival {
                id: ticket.id,
                first_wait: now,
                expires: expiry,
                ready: ticket.ready,
            });
            state.pending.len() - 1
        }
    };
    let ready_position = state.pending[..=slot]
        .iter()
        .filter(|entry| entry.ready)
        .count();
    if !held && ticket.ready && ready_position == 1 {
        let entry = state.pending.remove(slot);
        state.grants.push(Grant {
            id: entry.id,
            first_wait: entry.first_wait,
            granted: now,
            wait_s: now.saturating_sub(entry.first_wait),
        });
        Ok(json!({"state":state,"waiting":null}))
    } else {
        let first_wait = state.pending[slot].first_wait;
        Ok(json!({"state":state,"waiting":{"position":ready_position,"first_wait":first_wait}}))
    }
}

/// Decode the ticket envelope, leaving the owner token available for principal binding.
fn owner(encoded: &str) -> Result<Encoded, String> {
    let value = encoded
        .strip_prefix(OWNER_PREFIX)
        .ok_or("missing merge queue owner envelope")?;
    let encoded: Encoded = serde_json::from_str(value).map_err(|e| e.to_string())?;
    encoded.ticket.id.validate()?;
    if encoded.owner.len() != 32 || !encoded.owner.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("merge queue owner must be an opaque 32-hex nonce".into());
    }
    Ok(encoded)
}

/// Plan both writes against the adapter's live transaction and return typed refusals.
fn acquire(request: Acquire) -> Result<Value, (&'static str, String)> {
    let validation = |msg: &str| ("validation", msg.to_owned());
    if request.repo.starts_with(STATE_PREFIX) {
        return Err(validation("merge lock repository uses a reserved prefix"));
    }
    let ttl = request
        .ttl
        .as_u64()
        .filter(|ttl| (1..=DAY).contains(ttl))
        .ok_or_else(|| validation("ttl_s must be an integer in 1..86400"))?;
    let (nonce, ticket) = if request.wire.starts_with(OWNER_PREFIX) {
        if !matches!(request.role.as_str(), "router" | "system") {
            return Err((
                "forbidden",
                "only a landing steward may submit a ready ticket".into(),
            ));
        }
        let encoded = owner(&request.wire).map_err(|_| validation("invalid merge queue ticket"))?;
        (encoded.owner, Some(encoded.ticket))
    } else {
        (request.wire, None)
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
    let active = request.rows.iter().find(|row| row.repo == request.repo);
    let queued = request.rows.iter().find(|row| row.repo == queue_repo);
    let held = active.is_some_and(|row| !row.owner.is_empty() && row.expires_at > request.now);
    let same_owner = held && active.is_some_and(|row| row.owner == owner);
    let has_ticket = ticket.is_some();
    let mut writes = Vec::new();
    if has_ticket || queued.is_some() {
        let gate = decide(Request {
            repo: request.repo.clone(),
            state: queued.map_or(Value::Null, |row| json!(row.owner)),
            now: request.now,
            ttl,
            held,
            same_owner,
            ticket,
        })
        .map_err(|_| validation("invalid merge queue state"))?;
        writes.push(lease_write(&queue_repo, 0, &gate["state"].to_string(), 0));
        if !gate["waiting"].is_null() {
            if !has_ticket {
                return Err(("conflict", "merge lock has a queued ready batch".into()));
            }
            return Ok(json!({"writes":writes, "result":{"waiting":gate["waiting"]}}));
        }
    }
    if held && !same_owner {
        return Err((
            "conflict",
            "merge lock for repo is held by another owner".into(),
        ));
    }
    let token = active.map_or(1, |row| row.token + u64::from(!same_owner));
    writes.push(lease_write(&request.repo, token, &owner, request.now + ttl));
    Ok(json!({"writes":writes, "result":{"token":token,"owner":owner}}))
}

fn lease_write(repo: &str, token: u64, owner: &str, expires: u64) -> Value {
    json!([
        "INSERT INTO merge_locks(repo,token,owner,expires_at) VALUES(?,?,?,?) ON CONFLICT(repo) DO UPDATE SET token=excluded.token,owner=excluded.owner,expires_at=excluded.expires_at",
        [repo, token, owner, expires]
    ])
}

/// Read the private JSON lease-policy request from the Keeper adapter.
pub(crate) fn policy(action: &str, input: impl Read) -> i32 {
    let read = |error: serde_json::Error| error.to_string();
    let answer = match action {
        "merge-queue-acquire" => serde_json::from_reader(input)
            .map_err(read)
            .map(|request| acquire(request).unwrap_or_else(|refusal| json!({"refusal":refusal}))),
        "merge-queue" => serde_json::from_reader(input)
            .map_err(read)
            .and_then(decide),
        "merge-queue-owner" => serde_json::from_reader::<_, OwnerRequest>(input)
            .map_err(read)
            .and_then(|request| {
                if !request.steward {
                    return Err("only a landing steward may submit a ready ticket".into());
                }
                owner(&request.wire).map(|encoded| json!([encoded.owner, encoded.ticket]))
            }),
        "merge-queue-report" => serde_json::from_reader::<_, Report>(input)
            .map_err(read)
            .and_then(|report| {
                let mut state = State::decode(report.state)?;
                state.prune(report.now);
                let longest = state
                    .grants
                    .iter()
                    .map(|grant| grant.wait_s)
                    .max()
                    .unwrap_or(0);
                Ok(json!({"longest_wait_s":longest,"grants":state.grants,"pending":state.pending}))
            }),
        _ => unreachable!("validated lease action"),
    };
    match answer {
        Ok(result) => {
            println!("{result}");
            0
        }
        Err(error) => {
            eprintln!("merge queue: {error}");
            2
        }
    }
}

/// Validate the requested exact head before the Python lander enters its lease context.
pub(super) fn ready_lease(input: impl Read) -> Result<Value, String> {
    let (batch, pr, checks): (SavedBatch, u64, Option<String>) =
        serde_json::from_reader(input).map_err(|e| e.to_string())?;
    let head = batch.head.filter(|_| batch.status == "pushed" && batch.pr == Some(pr))
        .ok_or_else(|| format!("batch {:?} is {} with batch PR {}: push it first and pass its PR number (got #{pr})", batch.name, batch.status, batch.pr.map_or_else(|| "None".into(), |number| number.to_string())))?;
    let ready = Ready {
        repo: batch.repo,
        pr,
        checks: checks
            .unwrap_or_default()
            .split(',')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect(),
        id: Identity {
            batch_key: batch
                .plan
                .filter(|key| !key.is_empty())
                .unwrap_or(batch.name),
            head,
        },
    };
    ready.id.validate()?;
    if ready.pr == 0
        || !ready.repo.split_once('/').is_some_and(|(owner, repo)| {
            [owner, repo].into_iter().all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
            })
        })
    {
        return Err("merge queue requires a repository and PR number".into());
    }
    let pr = observe_pr(&ready)?;
    if pr["headRefOid"] != ready.id.head {
        return Err("merge lock refused: the batch PR head changed".into());
    }
    if pr["state"] != "MERGED" {
        if pr["state"] == "OPEN" && pr["isDraft"] == false {
            match verify_checks(&ready) {
                Ok(()) => {
                    let fresh = observe_pr(&ready)?;
                    if fresh["headRefOid"] != ready.id.head
                        || fresh["state"] != "OPEN"
                        || fresh["isDraft"] != false
                    {
                        return Err(
                            "merge lock refused: the batch PR changed while reading its checks"
                                .into(),
                        );
                    }
                }
                Err(error) if !on_main(&ready).unwrap_or(false) => return Err(error),
                Err(_) => {}
            }
        } else if !on_main(&ready)? {
            return Err("merge lock refused: the requested PR is not ready".into());
        }
    }
    Ok(json!({"repo":ready.repo,"ticket":Ticket { id:ready.id, ready:true }}))
}

/// Bind the check results to the current open PR head.
fn observe_pr(ready: &Ready) -> Result<Value, String> {
    let observed = crate::ci_watch::github::command(
        "gh",
        &[
            "pr",
            "view",
            &ready.pr.to_string(),
            "--repo",
            &ready.repo,
            "--json",
            "headRefOid,state,isDraft",
        ],
    )?;
    serde_json::from_str(&observed).map_err(|e| e.to_string())
}

/// A tested-fast-forward can still need settlement after its head reaches main.
fn on_main(ready: &Ready) -> Result<bool, String> {
    let query = format!("repos/{}/compare/{}...main", ready.repo, ready.id.head);
    let observed =
        crate::ci_watch::github::command("gh", &["api", &query, "--jq", ".merge_base_commit.sha"])?;
    Ok(observed.trim() == ready.id.head)
}

/// Check the required set, or the exact override set the legacy lander will verify.
fn verify_checks(ready: &Ready) -> Result<(), String> {
    use std::process::Command;
    let mut gh = Command::new("gh");
    gh.args(["pr", "checks", &ready.pr.to_string(), "--repo", &ready.repo]);
    if ready.checks.is_empty() {
        gh.arg("--required");
    }
    let output = gh
        .output()
        .map_err(|_| "cannot execute gh for merge lock readiness".to_string())?;
    if !(output.status.success()
        || !ready.checks.is_empty() && matches!(output.status.code(), Some(1 | 8)))
    {
        return Err("merge lock refused: the batch check request failed".into());
    }
    let stdout = std::str::from_utf8(&output.stdout).map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    for line in stdout.lines().filter(|line| !line.trim().is_empty()) {
        let mut cols = line.rsplitn(5, '\t');
        let (Some(bucket), Some(name)) = (cols.nth(3), cols.next()) else {
            return Err("merge lock refused: unreadable gh check row".into());
        };
        if !matches!(bucket, "pass" | "fail" | "pending" | "skipping" | "cancel") {
            return Err("merge lock refused: unknown gh check status".into());
        }
        rows.push((name, bucket));
    }
    let required: Vec<_> = rows
        .iter()
        .filter(|(name, _)| {
            ready.checks.is_empty() || ready.checks.iter().any(|check| check == name)
        })
        .collect();
    if required.is_empty()
        || required
            .iter()
            .any(|(_, bucket)| !matches!(*bucket, "pass" | "skipping"))
        || ready
            .checks
            .iter()
            .any(|check| !required.iter().any(|(name, _)| *name == check))
    {
        return Err("merge lock refused: the requested PR head is not ready".into());
    }
    Ok(())
}

/// Keep the legacy repo wire shape and carry the exact queued identity on acquisition.
pub(super) fn journal_body(input: impl Read) -> Result<Value, String> {
    let mut body: Value = serde_json::from_reader(input).map_err(|_| "invalid landing JSON")?;
    let Some(context) = body["repo"].as_object() else {
        return Ok(body);
    };
    let repo = context
        .get("repo")
        .and_then(Value::as_str)
        .ok_or("lease context missing repo")?
        .to_owned();
    if body["action"] == "acquire" {
        let ticket: Ticket = serde_json::from_value(
            context
                .get("ticket")
                .cloned()
                .ok_or("lease context missing ticket")?,
        )
        .map_err(|e| e.to_string())?;
        let owner = body["owner"]
            .as_str()
            .ok_or("lease context missing owner")?
            .to_owned();
        let encoded =
            serde_json::to_string(&Encoded { owner, ticket }).map_err(|e| e.to_string())?;
        body["owner"] = json!(format!("{OWNER_PREFIX}{encoded}"));
    }
    body["repo"] = json!(repo);
    Ok(body)
}
