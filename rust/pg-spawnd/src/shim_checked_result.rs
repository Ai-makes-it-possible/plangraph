//! Scoped MCP results stay on the invocation's inherited point-to-point broker.
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

const MAX_FRAME: usize = 16 * 1024 * 1024;

pub(super) async fn bridge<S>(stream: S) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (read, mut write) = tokio::io::split(stream);
    let mut socket = BufReader::new(read);
    let mut stdin = BufReader::new(super::BlockingStdin::default());
    let mut stdout = super::BlockingStdout::default();
    let mut outgoing = Vec::new();
    let mut incoming = Vec::new();
    let mut initialized = false;
    loop {
        tokio::select! {
            request = frame(&mut stdin, &mut outgoing) => {
                if !request? {
                    write.shutdown().await.map_err(|e| e.to_string())?;
                    let _ = tokio::time::timeout(super::flush_deadline(), async {
                        stdout.flush().await?;
                        stdout.write_all(&incoming).await?;
                        tokio::io::copy(&mut socket, &mut stdout).await?;
                        stdout.flush().await
                    }).await;
                    return Ok(());
                }
                if let Ok(message) = serde_json::from_slice::<Value>(&outgoing) {
                    initialized |= message["method"] == "notifications/initialized";
                    if let Some(response) = checked_response(message, initialized).await {
                        let mut bytes = serde_json::to_vec(&response).map_err(|e| e.to_string())?;
                        bytes.push(b'\n');
                        stdout.write_all(&bytes).await.map_err(|e| e.to_string())?;
                        outgoing.clear();
                        continue;
                    }
                }
                write.write_all(&outgoing).await.map_err(|e| e.to_string())?;
                outgoing.clear();
            }
            reply = frame(&mut socket, &mut incoming) => {
                if !reply? {
                    return stdout.flush().await.map_err(|e| e.to_string());
                }
                stdout.write_all(&incoming).await.map_err(|e| e.to_string())?;
                incoming.clear();
            }
        }
    }
}

async fn frame(
    reader: &mut (impl AsyncBufRead + Unpin),
    bytes: &mut Vec<u8>,
) -> Result<bool, String> {
    loop {
        let chunk = reader.fill_buf().await.map_err(|e| e.to_string())?;
        if chunk.is_empty() {
            return Ok(!bytes.is_empty());
        }
        let newline = chunk.iter().position(|b| *b == b'\n');
        let length = newline.map_or(chunk.len(), |index| index + 1);
        if bytes.len() + length > MAX_FRAME {
            return Err("MCP message exceeds frame limit".into());
        }
        bytes.extend_from_slice(&chunk[..length]);
        reader.consume(length);
        if newline.is_some() {
            return Ok(true);
        }
    }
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
