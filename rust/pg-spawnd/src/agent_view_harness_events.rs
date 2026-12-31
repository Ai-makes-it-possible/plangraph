//! Decode the allowlisted telemetry events of each harness.
use super::{session_tag, Cursor, Harness, Tokens, Value};

/// The UTC timestamp of a harness event.
fn stamp(row: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(row.as_str()?)
        .ok()
        .map(|at| at.timestamp())
}

/// A session id is only accepted from the harness's UUID field.
fn id(value: &Value) -> Option<String> {
    let value = value.as_str()?;
    if value.len() != 36
        || !value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
    {
        return None;
    }
    Some(session_tag(value))
}

/// Claude reports independent per-message counts. Codex reports cumulative counters.
fn tokens(value: &Value, harness: Harness) -> Option<Tokens> {
    let input = value["input_tokens"].as_u64()?;
    let output = value["output_tokens"].as_u64()?;
    let cached_input = match harness {
        Harness::Codex => value["cached_input_tokens"].as_u64(),
        Harness::Claude => value["cache_read_input_tokens"].as_u64(),
    }
    .unwrap_or_default();
    let cache_creation = value["cache_creation_input_tokens"]
        .as_u64()
        .unwrap_or_default();
    let reasoning = value["reasoning_output_tokens"]
        .as_u64()
        .unwrap_or_default();
    let total = match harness {
        Harness::Codex => value["total_tokens"].as_u64()?,
        Harness::Claude => input
            .saturating_add(cached_input)
            .saturating_add(cache_creation)
            .saturating_add(output),
    };
    Some(Tokens {
        input,
        cached_input,
        cache_creation,
        output,
        reasoning,
        total,
    })
}

impl Cursor {
    /// Fold only named metadata, discarding the rest of the decoded line.
    pub(super) fn event(&mut self, row: &Value, harness: Harness) {
        let Some(at) = stamp(&row["timestamp"]) else {
            return;
        };
        match harness {
            Harness::Codex => self.codex(row, at),
            Harness::Claude => self.claude(row, at),
        }
    }

    /// Codex provides the turn boundaries and a cumulative usage object.
    fn codex(&mut self, row: &Value, at: i64) {
        let body = &row["payload"];
        match (row["type"].as_str(), body["type"].as_str()) {
            (Some("session_meta"), _) => {
                let Some(id) = id(&body["id"]) else { return };
                self.summary.id = id;
                self.summary.started = Some(stamp(&body["timestamp"]).unwrap_or(at));
                self.cwd = body["cwd"].as_str().map(Into::into);
            }
            (Some("turn_context"), _) => {
                self.summary.model = body["model"]
                    .as_str()
                    .map(str::to_owned)
                    .or(self.summary.model.take());
                self.summary.ended = None;
            }
            (Some("event_msg"), Some("task_started")) => self.summary.ended = None,
            (Some("event_msg"), Some("task_complete" | "turn_aborted")) => {
                self.summary.ended = Some(at)
            }
            (Some("event_msg"), Some("token_count")) => {
                if let Some(usage) = tokens(&body["info"]["total_token_usage"], Harness::Codex) {
                    self.summary.tokens = Some(usage);
                }
            }
            _ => return,
        }
        self.summary.last = Some(self.summary.last.unwrap_or(at).max(at));
    }

    /// Claude assistant entries can repeat the same message with updated usage.
    fn claude(&mut self, row: &Value, at: i64) {
        if row["isSidechain"] == true || !matches!(row["type"].as_str(), Some("user" | "assistant"))
        {
            return;
        }
        let Some(id) = id(&row["sessionId"]) else {
            return;
        };
        self.summary.id = id;
        self.summary.claude = true;
        self.summary.started = Some(self.summary.started.unwrap_or(at).min(at));
        self.summary.last = Some(self.summary.last.unwrap_or(at).max(at));
        if let Some(path) = row["cwd"].as_str() {
            self.cwd.get_or_insert_with(|| path.into());
        }
        let msg = &row["message"];
        if row["type"] != "assistant" {
            return;
        }
        if let Some(model) = msg["model"]
            .as_str()
            .filter(|model| !model.starts_with('<'))
        {
            self.summary.model = Some(model.into());
        }
        if let Some((key, usage)) = msg["id"]
            .as_str()
            .zip(tokens(&msg["usage"], Harness::Claude))
        {
            self.claude_usage.insert(key.to_owned(), usage);
        }
    }
}
