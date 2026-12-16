//! Dispatch a multi-family split review through the running review supervisor.
use serde_json::{json, Value};
use std::io::{Read, Write};

/// Read a scoped dispatch request on stdin and print the durable seat envelope.
pub(crate) fn run(out: &mut dyn Write, tool: &str) -> Result<(), String> {
    let mut input = Vec::new();
    std::io::stdin()
        .take(8 * 1024 * 1024)
        .read_to_end(&mut input)
        .map_err(|e| e.to_string())?;
    let args: serde_json::Map<String, Value> =
        serde_json::from_slice(&input).map_err(|e| e.to_string())?;
    let response = dispatch(args, tool)?;
    serde_json::to_writer(&mut *out, &response).map_err(|e| e.to_string())?;
    writeln!(out).map_err(|e| e.to_string())
}

#[cfg(any(unix, windows))]
/// Keep an attached native writer's review wait within its phase budget.
fn dispatch(args: serde_json::Map<String, Value>, tool: &str) -> Result<Value, String> {
    let deadline = args
        .get("card")
        .and_then(|card| card["native_review_deadline_unix"].as_f64());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let Some(deadline) = deadline else {
            return request(args, tool).await;
        };
        let remaining = (deadline - pg_worker_core::run::finalize::now()).clamp(0.0, 86400.0);
        tokio::time::timeout(
            std::time::Duration::from_secs_f64(remaining),
            request(args, tool),
        )
        .await
        .map_err(|_| "review_deadline: split review family coverage still outstanding")?
    })
}

/// Submit the review request and wait for the matching supervisor response.
#[cfg(any(unix, windows))]
async fn request(args: serde_json::Map<String, Value>, tool: &str) -> Result<Value, String> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let preview = tool == "plangraph_agent_route";
    #[cfg(unix)]
    let stream = {
        if preview && std::env::var_os("XDG_RUNTIME_DIR").is_none_or(|value| value.is_empty()) {
            return Ok(json!({"supervisor_unavailable":true}));
        }
        let path = crate::transport_unix::resolve_socket_path(None)?;
        if preview {
            crate::transport_unix::connect_optional(&path).await?
        } else {
            Some(crate::transport_unix::connect(&path).await?)
        }
    };
    #[cfg(windows)]
    let stream = if preview {
        crate::transport_windows::connect_optional().await?
    } else {
        Some(crate::transport_windows::connect().await?)
    };
    let Some(stream) = stream else {
        return Ok(json!({"supervisor_unavailable":true}));
    };
    let mut stream = BufReader::new(stream);
    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"protocolVersion":"2025-03-26","capabilities":{},
                "clientInfo":{"name":"plangraph-review","version":"1"}}});
    stream
        .write_all(format!("{initialize}\n").as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut line = String::new();
    stream
        .read_line(&mut line)
        .await
        .map_err(|e| e.to_string())?;
    let initialized: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    if initialized["id"] != 1 || initialized["result"].is_null() {
        return Err("review supervisor did not initialize".into());
    }
    let notify = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    let call = json!({"jsonrpc":"2.0","id":2,"method":"tools/call",
            "params":{"name":tool,"arguments":args}});
    stream
        .write_all(format!("{notify}\n{call}\n").as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    loop {
        line.clear();
        if stream
            .read_line(&mut line)
            .await
            .map_err(|e| e.to_string())?
            == 0
        {
            return Err("review supervisor closed without a receipt".into());
        }
        let response: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
        if response["id"] != 2 {
            continue;
        }
        if let Some(error) = response["error"]["message"].as_str() {
            return Err(error.to_owned());
        }
        let body = response["result"]["content"][0]["text"]
            .as_str()
            .ok_or("review supervisor returned no receipt")?;
        return serde_json::from_str(body).map_err(|e| e.to_string());
    }
}

#[cfg(not(any(unix, windows)))]
fn dispatch(_args: serde_json::Map<String, Value>, _tool: &str) -> Result<Value, String> {
    Err("review dispatch requires a local review supervisor".into())
}
