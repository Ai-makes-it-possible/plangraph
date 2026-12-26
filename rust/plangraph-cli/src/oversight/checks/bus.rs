use super::{sessions, Context, Observation};
use crate::oversight::finding::{Severity, Signal};
use crate::oversight::probe::Probe;
use crate::oversight::send::{spool_dir, STAGING};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const PAGE_LIMIT: usize = 1000;
const ASK_RETENTION_SECONDS: i64 = 7 * 24 * 60 * 60;

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Cursor {
    seq: u64,
    asks: BTreeMap<String, Ask>,
}

impl Cursor {
    /// Discard asks after the response tracking window ends.
    pub(super) fn expire(&mut self, now: i64) {
        self.asks
            .retain(|_, ask| now.saturating_sub(ask.at) <= ASK_RETENTION_SECONDS);
    }
}

#[derive(Deserialize, Serialize)]
struct Ask {
    #[serde(default)]
    seq: u64,
    at: i64,
    sender: String,
    recipient: String,
    trace: String,
}

/// Check pending asks or spool backlog using the configured data source.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    if ctx.check.id == "bus.spool" {
        let path = spool_dir(|name| ctx.probe.setting(name), ctx.home);
        let signals = spool(ctx.probe, &path, ctx.host, ctx.now, ctx.check.limit)?;
        return Ok(Observation {
            blind: None,
            signals,
            data: Value::Null,
            complete: true,
        });
    }
    let mut cursor: Cursor = if ctx.prior.is_null() {
        Cursor::default()
    } else {
        serde_json::from_value(ctx.prior.clone()).map_err(|_| "invalid bus message cursor")?
    };
    // Replay older tracked asks so a subsequent Keeper receipt can identify their sequence.
    if cursor.asks.values().any(|ask| ask.seq == 0) {
        cursor = Cursor::default();
    }
    let bytes = ctx
        .probe
        .http_get(&format!("v1/messages?since={}", cursor.seq), true)?;
    let document: Value =
        serde_json::from_slice(&bytes).map_err(|_| "invalid keeper messages response")?;
    let routes = match ctx.probe.setting("FLEET_MSG_INVENTORY") {
        Some(path) => {
            let bytes = ctx
                .probe
                .read_file(Path::new(path))?
                .ok_or("fleet bus inventory missing")?;
            let inventory: Value =
                serde_json::from_slice(&bytes).map_err(|_| "invalid fleet bus inventory")?;
            match inventory.get("agents").filter(|value| !value.is_null()) {
                Some(agents) => serde_json::from_value(agents.clone())
                    .map_err(|_| "invalid fleet bus agent routes")?,
                None => BTreeMap::new(),
            }
        }
        None => BTreeMap::new(),
    };
    let count = read_page(&mut cursor, &document["rows"], &routes)?;
    cursor.expire(ctx.now);
    if count == PAGE_LIMIT {
        // A later page may contain a reply, so publish no conclusion until caught up.
        return Ok(Observation {
            blind: None,
            signals: vec![],
            data: json!(cursor),
            complete: false,
        });
    }
    let (sessions, unreadable) = sessions::read_sessions(ctx, false)?;
    let known_live: BTreeSet<_> = sessions.into_iter().map(|session| session.role).collect();
    let signals = pending(&cursor, &known_live, ctx.now, ctx.check.limit);
    Ok(Observation {
        blind: (unreadable > 0).then(|| format!("{unreadable} session records are unreadable")),
        signals,
        data: json!(cursor),
        complete: unreadable == 0,
    })
}

/// Apply message rows in sequence and retain unresolved asks.
pub(super) fn read_page(
    cursor: &mut Cursor,
    page: &Value,
    routes: &BTreeMap<String, String>,
) -> Result<usize, String> {
    let rows = page
        .as_array()
        .ok_or("keeper messages response has no rows")?;
    if rows.len() > PAGE_LIMIT {
        return Err("keeper messages response exceeds its page limit".into());
    }
    for row in rows {
        let seq = row["seq"].as_u64().ok_or("message has no sequence")?;
        if seq <= cursor.seq {
            return Err("keeper message sequence did not advance".into());
        }
        let recipient = row["to"].as_str().ok_or("message has no recipient")?;
        let body = &row["body"];
        if recipient == "bus-ack" {
            // Keeper reserves this recipient for its authenticated acknowledgement verb.
            if let Some(ack) = body["ack"].as_u64().filter(|&ack| ack < seq) {
                if row["trace_id"] == format!("ack:{ack}") {
                    cursor.asks.retain(|_, ask| ask.seq != ack);
                }
            }
            cursor.seq = seq;
            continue;
        }
        let text = body
            .as_str()
            .or_else(|| body["text"].as_str())
            .unwrap_or_default();
        let structured = serde_json::from_str::<Value>(text).ok();
        let body = structured.as_ref().unwrap_or(body);
        let mut words = text.split_whitespace();
        let tag = body["kind"]
            .as_str()
            .or_else(|| words.next())
            .unwrap_or_default()
            .trim_end_matches(':');
        let id = row["msg_id"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("seq-{seq}"));
        let host = row["from"].as_str().ok_or("message has no sender")?;
        let sender = body["from_role"]
            .as_str()
            .filter(|role| same_address(routes, role, host))
            .unwrap_or(host);
        let trace = row["trace_id"].as_str().unwrap_or_default();
        if matches!(tag, "ASK" | "ASK-GROUP" | "QUERY" | "QUESTION" | "GO-REQ")
            && row["delivery"] != "confirmed"
        {
            let at = row["ts"].as_i64().ok_or("ask message has no timestamp")? / 1000;
            cursor.asks.insert(
                id,
                Ask {
                    seq,
                    at,
                    sender: sender.into(),
                    recipient: recipient.into(),
                    trace: trace.into(),
                },
            );
        } else if matches!(tag, "ANSWER" | "REPLY" | "GO" | "ACK" | "BLOCKED") {
            let reply_to = body["reply_to"].as_str().or_else(|| words.next());
            cursor.asks.retain(|id, ask| {
                !(same_address(routes, &ask.recipient, sender)
                    && same_address(routes, recipient, &ask.sender)
                    && (reply_to.is_some_and(|reply| id == reply)
                        || (!trace.is_empty() && ask.trace == trace)))
            });
        }
        cursor.seq = seq;
    }
    Ok(rows.len())
}

/// Match a role or its signed host without treating distinct roles on one host as aliases.
fn same_address(routes: &BTreeMap<String, String>, address: &str, sender: &str) -> bool {
    address == sender
        || routes.get(address).is_some_and(|host| host == sender)
        || routes.get(sender).is_some_and(|host| host == address)
}

/// Find aged asks addressed to live sessions.
pub(super) fn pending(
    cursor: &Cursor,
    live: &BTreeSet<String>,
    now: i64,
    limit: i64,
) -> Vec<Signal> {
    cursor
        .asks
        .iter()
        .filter_map(|(id, ask)| {
            let age = now.saturating_sub(ask.at);
            if age < limit {
                return None;
            }
            let severity = if live.contains(&ask.recipient) {
                Severity::Warn
            } else {
                Severity::Urgent
            };
            let mut signal = Signal::new(id, severity, "a fleet bus ask has no recorded reply");
            signal.key = Some(format!("bus.unanswered:{id}"));
            signal.evidence = json!({"message_id":id,"recipient":ask.recipient,"age_seconds":age});
            Some(signal)
        })
        .collect()
}

/// Report the oldest unpublished bus message.
pub(super) fn spool(
    probe: &dyn Probe,
    path: &Path,
    host: &str,
    now: i64,
    limit: i64,
) -> Result<Vec<Signal>, String> {
    let mut old = 0;
    let mut oldest = 0;
    let staging = path.join(STAGING);
    let mut files = probe.list_dir(path)?;
    if probe.stat(&staging)?.is_none_or(|meta| meta.dir) {
        let staged = probe.list_dir(&staging)?;
        // A killed run can leave a message in its private, one-level attempt directory.
        for attempt in staged.iter().filter(|entry| {
            entry
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("attempt-"))
        }) {
            if probe.stat(attempt)?.is_some_and(|meta| meta.dir) {
                files.extend(probe.list_dir(attempt)?);
            }
        }
        files.extend(staged);
    }
    for file in files {
        if file.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let Some(meta) = probe.stat(&file)? else {
            continue;
        };
        if !meta.file {
            continue;
        }
        let Some(bytes) = probe.read_file(&file)? else {
            continue;
        };
        let at = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|row| row["created"].as_i64())
            .unwrap_or(meta.modified);
        let age = now.saturating_sub(at);
        if age > limit {
            old += 1;
            oldest = oldest.max(age);
        }
    }
    if old == 0 {
        return Ok(vec![]);
    }
    let mut signal = Signal::new(
        "",
        Severity::Warn,
        "fleet-message spool contains overdue messages",
    );
    signal.key = Some(format!("bus.spool:{host}"));
    signal.evidence = json!({"overdue":old,"oldest_seconds":oldest});
    Ok(vec![signal])
}
