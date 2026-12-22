//! Scoped MCP results stay on the invocation's inherited point-to-point broker.
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

const MAX_REQUEST: usize = 16 * 1024 * 1024;

/// Forward ordinary traffic and intercept only complete scoped MCP requests.
pub(super) async fn requests(
    stdin: impl AsyncRead + Unpin,
    socket: &mut (impl AsyncWrite + Unpin),
    replies: mpsc::Sender<Vec<u8>>,
) -> std::io::Result<()> {
    let mut stdin = BufReader::new(stdin);
    let mut buffer = Vec::new();
    let mut bypass = false;
    let mut initialized = false;
    loop {
        let chunk = stdin.fill_buf().await?;
        if chunk.is_empty() {
            if !buffer.is_empty() {
                dispatch(&buffer, &mut initialized, socket, &replies).await?;
            }
            return Ok(());
        }
        let newline = chunk.iter().position(|byte| *byte == b'\n');
        let length = newline.map_or(chunk.len(), |index| index + 1);
        if !bypass && buffer.len() + length > MAX_REQUEST {
            socket.write_all(&buffer).await?;
            buffer.clear();
            bypass = true;
        }
        if bypass {
            socket.write_all(&chunk[..length]).await?;
        } else {
            buffer.extend_from_slice(&chunk[..length]);
        }
        stdin.consume(length);
        if newline.is_none() {
            continue;
        }
        if !bypass {
            dispatch(&buffer, &mut initialized, socket, &replies).await?;
            buffer.clear();
        }
        bypass = false;
    }
}

/// Intercept a complete scoped message, preserving the bytes of ordinary traffic.
async fn dispatch(
    bytes: &[u8],
    initialized: &mut bool,
    socket: &mut (impl AsyncWrite + Unpin),
    replies: &mpsc::Sender<Vec<u8>>,
) -> std::io::Result<()> {
    if let Ok(message) = serde_json::from_slice::<Value>(bytes) {
        *initialized |= message["method"] == "notifications/initialized";
        if let Some(reply) = checked_response(message, *initialized).await {
            let mut reply = serde_json::to_vec(&reply)?;
            reply.push(b'\n');
            return replies.send(reply).await.map_err(std::io::Error::other);
        }
    }
    socket.write_all(bytes).await
}

async fn checked_response(message: Value, initialized: bool) -> Option<Value> {
    let params = &message["params"];
    let args = params["arguments"].as_object()?;
    if message["jsonrpc"] != "2.0"
        || message["method"] != "tools/call"
        || params["name"] != "plangraph_agent_result"
        || !(args.contains_key("checked_item") || args.contains_key("checked_head"))
    {
        return None;
    }
    let id = message.get("id")?.clone();
    if !id.is_string() && !id.is_i64() && !id.is_u64() {
        return None;
    }
    let result = if !initialized {
        Err("MCP session is not initialized".into())
    } else {
        tokio::task::spawn_blocking(move || {
            let args = &message["params"]["arguments"];
            let field = |key: &str| args[key].as_str().ok_or("invalid checked review scope");
            pg_worker_core::review_split::checked_review(
                field("run_id")?,
                field("checked_item")?,
                field("checked_head")?,
            )
        })
        .await
        .unwrap_or_else(|_| Err("checked result task failed".into()))
    };
    let (text, error) = match result {
        Ok(result) => (result.to_string(), false),
        Err(error) => (error, true),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":{
        "content":[{"type":"text","text":text}],"isError":error
    }}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bypass a large ordinary request without losing bytes or skipping the next checked call.
    #[tokio::test]
    async fn oversized_request_is_forwarded_before_checked_calls_including_eof() {
        let ordinary = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"padding":"x".repeat(MAX_REQUEST)}});
        let initialized = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        let forwarded = format!("{ordinary}\n{initialized}\n");
        let call = |id| {
            json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{
                "name":"plangraph_agent_result","arguments":{"run_id":"run-demo","checked_item":"demo:CHECKED"}
            }})
        };
        let input = format!("{forwarded}{}\n{}", call(2), call(3));
        let mut output = Vec::new();
        let (send, mut replies) = mpsc::channel(2);
        requests(input.as_bytes(), &mut output, send).await.unwrap();
        assert_eq!(output, forwarded.as_bytes());
        for id in [2, 3] {
            let reply: Value = serde_json::from_slice(&replies.recv().await.unwrap()).unwrap();
            assert_eq!(reply["id"], id);
            assert_eq!(
                reply["result"]["content"][0]["text"],
                "invalid checked review scope"
            );
        }
        assert!(replies.recv().await.is_none());
    }

    #[tokio::test]
    async fn checked_calls_require_initialization_complete_scope_and_private_broker() {
        let mut call = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
            "name":"plangraph_agent_result","arguments":{"run_id":"run-demo"}
        }});
        assert!(checked_response(call.clone(), true).await.is_none());
        call["params"]["arguments"]["checked_item"] = json!("demo:CHECKED");
        assert_eq!(
            checked_response(call.clone(), false).await.unwrap()["result"]["content"][0]["text"],
            "MCP session is not initialized"
        );
        assert_eq!(
            checked_response(call.clone(), true).await.unwrap()["result"]["content"][0]["text"],
            "invalid checked review scope"
        );
        call["params"]["arguments"]["run_id"] = json!(format!("run-{}", "a".repeat(12)));
        call["params"]["arguments"]["checked_head"] = json!("b".repeat(40));
        assert_eq!(
            checked_response(call, true).await.unwrap()["result"]["content"][0]["text"],
            "checked result grant unavailable"
        );
    }
}
