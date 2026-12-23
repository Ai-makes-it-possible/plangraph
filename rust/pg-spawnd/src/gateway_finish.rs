//! The finish reason of one gateway attempt, from the call log row and the client's last step.
//! A gateway that stores no contents of calls has no finish reason on its row (D-4018).
use serde_json::{json, Value};
use std::io::{Read, Write};

/// The refusal for two sources that name different ends of the same answer.
pub(crate) const CONFLICT: &str = "gateway and client finish reasons differ";

/// A finish reason and the side that reported it.
pub(crate) type Finish = (String, &'static str);

/// The structured stop reasons a record may carry.
pub(crate) fn known(reason: &str) -> bool {
    matches!(
        reason,
        "stop"
            | "end_turn"
            | "length"
            | "max_tokens"
            | "tool-calls"
            | "tool_calls"
            | "content_filter"
            | "refusal"
            | "error"
            | "stop_sequence"
    )
}

/// Providers and clients spell the same end of an answer in different ways.
fn meaning(reason: &str) -> &str {
    match reason {
        "end_turn" => "stop",
        "max_tokens" => "length",
        "tool_calls" => "tool-calls",
        other => other,
    }
}

/// The row speaks first; the client's last step stands in when the row has no reason.
pub(crate) fn settle(
    gateway: Option<&str>,
    client: Option<&str>,
) -> Result<Option<Finish>, &'static str> {
    if let (Some(row), Some(event)) = (gateway, client) {
        if meaning(row) != meaning(event) {
            return Err(CONFLICT);
        }
    }
    Ok(gateway
        .map(|reason| (reason, "gateway"))
        .or_else(|| {
            client
                .filter(|reason| known(reason))
                .map(|reason| (reason, "client"))
        })
        .map(|(reason, source)| (reason.to_owned(), source)))
}

/// `pg-spawnd gateway-finish` settles a given call-log row and the step events of its run.
/// Standard input holds `{"tag":..,"row":..,"events":[..]}`; a failed or foreign row gives none.
pub(crate) fn execute(input: impl Read, out: &mut dyn Write) -> Result<(), String> {
    const MAX_BYTES: u64 = 8 * 1024 * 1024;
    let request: Value = serde_json::from_reader(input.take(MAX_BYTES))
        .map_err(|_| "gateway-finish reads one JSON request from standard input")?;
    let row = &request["row"];
    let succeeded = request["tag"]
        .as_str()
        .is_some_and(|tag| crate::gateway_witness::succeeded(row, tag));
    let client = request["events"].as_array().and_then(|events| {
        events
            .iter()
            .rev()
            .find(|event| event["event"] == "opencode_step_finish")
            .and_then(|event| event["finish_reason"].as_str())
    });
    let settled = if succeeded {
        settle(crate::gateway_witness::row_finish(row).as_deref(), client)
    } else {
        Ok(None)
    };
    let reply = match settled {
        Ok(Some((reason, source))) => json!({"finish_reason":reason,"finish_reason_source":source}),
        Ok(None) => json!({"finish_reason":null,"finish_reason_source":null}),
        Err(refused) => {
            eprintln!("gateway-finish: refused: {refused}");
            json!({"finish_reason":null,"finish_reason_source":null,"refused":refused})
        }
    };
    writeln!(out, "{reply}").map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run the command on one request and return its reply.
    fn reply(request: Value) -> Value {
        let mut out = Vec::new();
        execute(request.to_string().as_bytes(), &mut out).unwrap();
        serde_json::from_slice(&out).unwrap()
    }

    /// The command keeps the row first, falls back to the last step and refuses a conflict.
    #[test]
    fn command_settles_row_and_step_events() {
        let row = json!({"sessionTag":"t","status":200,"model":"opencode-go/muse"});
        let step = |reason: &str| json!({"event":"opencode_step_finish","finish_reason":reason});
        let with =
            |row: &Value, events: Vec<Value>| reply(json!({"tag":"t","row":row,"events":events}));
        assert_eq!(
            with(&row, vec![step("tool-calls"), step("stop")]),
            json!({"finish_reason":"stop","finish_reason_source":"client"})
        );
        assert_eq!(with(&row, vec![step("length")])["finish_reason"], "length");
        assert!(with(&row, vec![])["finish_reason"].is_null());
        let mut named = row.clone();
        named["finishReason"] = json!("end_turn");
        assert_eq!(
            with(&named, vec![step("stop")]),
            json!({"finish_reason":"end_turn","finish_reason_source":"gateway"})
        );
        let conflict = with(&named, vec![step("length")]);
        assert!(conflict["finish_reason"].is_null());
        assert_eq!(conflict["refused"], CONFLICT);
        named["finishReason"] = json!("stop");
        assert_eq!(
            with(&named, vec![step("stop_sequence")])["refused"],
            CONFLICT
        );
        let mut failed = row.clone();
        failed["status"] = json!(429);
        assert!(with(&failed, vec![step("stop")])["finish_reason"].is_null());
        assert!(
            reply(json!({"tag":"other","row":row,"events":[step("stop")]}))["finish_reason"]
                .is_null()
        );
    }
}
