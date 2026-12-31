//! Keeper HTTP response decoding: status first, then body; the error names route and status.
use super::*;
use std::io::{Seek, Write};

pub const MERGE_INDEX_EXPIRED: &str = "merge_index_expired";
pub const MERGE_INDEX_RUNNING: &str = "merge_index_running";

/// Negotiate gzip for snapshot GETs and retry a curl initialization refusal within the same budget.
pub(super) fn keeper_request(
    env: &Env,
    verb: &str,
    body: Option<Value>,
    max_time_secs: u32,
    end: Option<Instant>,
    started: &mut bool,
) -> Result<std::process::Output, String> {
    let curl_deadline = Instant::now() + Duration::from_secs(max_time_secs.into());
    let compressed = body.is_none() && verb.split('?').next() == Some("snapshot");
    let response = run_curl(
        env,
        verb,
        body.as_ref(),
        max_time_secs,
        end,
        compressed,
        started,
    )?;
    // curl exits 2 when it cannot initialize an option and 4 when a feature was not built in.
    if compressed && matches!(response.status.code(), Some(2 | 4)) {
        *started = false;
        let end = end.map_or(curl_deadline, |end| end.min(curl_deadline));
        return run_curl(env, verb, None, max_time_secs, Some(end), false, started);
    }
    Ok(response)
}

/// Run one request with the existing deadline, diagnostics and protected curl config.
fn run_curl(
    env: &Env,
    verb: &str,
    body: Option<&Value>,
    max_time_secs: u32,
    end: Option<Instant>,
    compressed: bool,
    started: &mut bool,
) -> Result<std::process::Output, String> {
    let max_time_secs = match end {
        Some(end) => request_limit(end, Instant::now(), max_time_secs).ok_or(DEADLINE)?,
        None => max_time_secs,
    };
    let url = env.get("PG_URL").ok_or("PG_URL missing")?;
    let path = env.get("PG_TOKEN_FILE").ok_or("PG_TOKEN_FILE missing")?;
    let token = fs::read_to_string(path).map_err(|_| "keeper token file unreadable")?;
    let token = token.trim();
    if token.is_empty()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.=+/".contains(&b))
    {
        return Err("invalid keeper token".into());
    }
    let config = format!("header = \"Authorization: Bearer {token}\"\n");
    let mut input = tempfile::tempfile().map_err(|_| "keeper request failed")?;
    input
        .write_all(config.as_bytes())
        .and_then(|_| input.rewind())
        .map_err(|_| "keeper request failed")?;
    let mut cmd = Command::new("curl");
    cmd.envs(env);
    cmd.args([
        "--disable",
        "--silent",
        "--max-time",
        &max_time_secs.to_string(),
        "--proto",
        "=http,https",
        "--config",
        "-",
        "--write-out",
        "\n%{http_code}\n%{content_type}\n%{size_download}",
    ])
    .arg(format!("{}/v1/{verb}", url.trim_end_matches('/')))
    .stdin(input);
    if compressed {
        cmd.arg("--compressed");
    }
    if let Some(body) = body {
        cmd.args([
            "--header",
            "Content-Type: application/json",
            "--data",
            &body.to_string(),
        ]);
    }
    let window = end.map(|end| (end, end));
    capture_until(&mut cmd, window, started, false, Ok).map_err(command_error)
}

fn safe_diagnostic_field(raw: &str, max: usize) -> String {
    raw.chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || "?=&_./-+".contains(*ch))
        .take(max)
        .collect()
}

pub(super) fn http_response(raw: &[u8], route: &str) -> Result<Value, String> {
    let pick_card =
        route.starts_with("show?") && route.split(['?', '&']).any(|part| part == "pick_card=1");
    let raw = raw.strip_suffix(b"\n").unwrap_or(raw);
    let mut parts = raw.rsplitn(4, |byte| *byte == b'\n');
    let tail = parts.next().ok_or("keeper response missing status")?;
    let before_tail = parts.next();
    let before_type = parts.next();
    let body_and_status = parts.next();
    let new_trailer = before_type
        .and_then(|status| std::str::from_utf8(status).ok())
        .and_then(|status| status.parse::<u16>().ok())
        .zip(
            std::str::from_utf8(tail)
                .ok()
                .and_then(|size| size.parse::<u64>().ok()),
        );
    let (body, status_text, content_type, reported_size) = if let Some((_, size)) = new_trailer {
        (
            body_and_status.unwrap_or_default(),
            before_type.unwrap_or_default(),
            before_tail.unwrap_or(b"unknown"),
            Some(size),
        )
    } else {
        // Compatibility for recorded responses using the original status-only trailer.
        let status = tail;
        let body_end = raw.len().saturating_sub(status.len() + 1);
        (&raw[..body_end], status, b"unknown".as_slice(), None)
    };
    let status = std::str::from_utf8(status_text)
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("invalid HTTP status")?;
    let content_type =
        safe_diagnostic_field(std::str::from_utf8(content_type).unwrap_or("unknown"), 64);
    let route = safe_diagnostic_field(
        route
            .split('?')
            .next()
            .unwrap_or(route)
            .split('/')
            .next()
            .unwrap_or(route),
        80,
    );
    let body_size = reported_size.unwrap_or(body.len() as u64);
    let utc = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let diagnostic = format!("route={route} status={status} utc={utc} content_type={content_type} body_bytes={body_size}");
    if !(200..300).contains(&status) {
        // Valid Keeper JSON keeps the domain refusals; other bodies retain the HTTP status.
        let Ok(body) = serde_json::from_slice::<Value>(body) else {
            return Err(format!("keeper HTTP error: {diagnostic}"));
        };
        if pick_card
            && status == 404
            && body["error"] == "not_found"
            && body["msg"]
                .as_str()
                .is_some_and(|msg| msg.starts_with("no card for "))
        {
            return Err("item_card_missing".into());
        }
        return http_error_body(&route, status, &body, diagnostic);
    }
    if body.is_empty() {
        return Err(format!(
            "keeper response missing required JSON: {diagnostic} line=1 column=0"
        ));
    }
    let body: Value = serde_json::from_slice(body).map_err(|error| {
        format!(
            "keeper response invalid JSON: {diagnostic} line={} column={}",
            error.line(),
            error.column()
        )
    })?;
    Ok(body)
}

/// Report Keeper refusal details while keeping feeder claim and release codes stable.
fn http_error_body(
    route: &str,
    status: u16,
    body: &Value,
    diagnostic: String,
) -> Result<Value, String> {
    let code = body["error"].as_str().unwrap_or("");
    if route == "land" && (300..500).contains(&status) && !code.is_empty() {
        if let Some(message) = body["msg"].as_str().filter(|msg| !msg.trim().is_empty()) {
            let message = scrubbed_message(message);
            return Err(format!(
                "item_refused:{} (HTTP {status}): {message}",
                safe_diagnostic_field(&pg_worker_core::redact::redact(code), 80)
            ));
        }
    }
    if status == 409 && matches!(code, MERGE_INDEX_EXPIRED | MERGE_INDEX_RUNNING) {
        return Err(if route == "close_merged_auto" {
            format!("{code} {}", refusal_details(status, code, body))
        } else {
            code.to_owned()
        });
    }
    let report = || {
        if code.is_empty() {
            format!("keeper HTTP error: {diagnostic}")
        } else {
            format!(
                "keeper HTTP error: {} {diagnostic}",
                refusal_details(status, code, body)
            )
        }
    };
    if route == "close_merged_auto" || !(400..500).contains(&status) {
        return Err(report());
    }
    if body["msg"]
        .as_str()
        .is_some_and(|s| s.contains("cannot read decisions"))
    {
        return Err("keeper decisions unavailable".into());
    }
    if status == 409 && route == "claim" && matches!(code, "needs_spec" | "unknown") {
        // The list of dropped items keeps what is missing, or why main could not be read.
        let message = scrubbed_message(body["msg"].as_str().unwrap_or(""));
        Err(format!("item_refused:{code}: {message}"))
    } else if matches!(
        code,
        "bad_state" | "conflict" | "epoch_stale" | "stale" | "not_ready" | "locked"
    ) {
        Err(format!("item_refused:{code}"))
    } else {
        Err(report())
    }
}

/// Bound Keeper response text before including it in a one-line diagnostic.
fn refusal_details(status: u16, code: &str, body: &Value) -> String {
    let code = safe_diagnostic_field(&pg_worker_core::redact::redact(code), 80);
    let message = scrubbed_message(body["msg"].as_str().unwrap_or(""));
    format!("http={status} error={code} msg={message}")
}

/// Keep shared journal diagnostics bounded, single-line, and scrubbed.
fn scrubbed_message(message: &str) -> String {
    pg_worker_core::redact::redact(message)
        .replace(char::is_control, " ")
        .chars()
        .take(200)
        .collect()
}

#[cfg(test)]
mod pick_card_tests;

#[cfg(test)]
mod http_response_tests {
    use super::http_response;

    const EMPTY_HTTP_RESPONSE: &[u8] =
        include_bytes!("../../../tests/fixtures/feeder-transport/empty-http-response.txt");
    const NON_JSON_HTTP_RESPONSE: &[u8] =
        include_bytes!("../../../tests/fixtures/feeder-transport/non-json-http-response.txt");
    const EMPTY_502_RESPONSE: &[u8] =
        include_bytes!("../../../tests/fixtures/feeder-transport/http-502-empty.txt");
    const NON_JSON_SUCCESS_RESPONSE: &[u8] = include_bytes!(
        "../../../tests/fixtures/feeder-transport/non-json-success-http-response.txt"
    );
    const EMPTY_204_RESPONSE: &[u8] =
        include_bytes!("../../../tests/fixtures/feeder-transport/empty-success-204.txt");

    /// Keeper JSON diagnostics survive both client and server errors.
    #[test]
    fn round2_keeper_http_errors_keep_scrubbed_details() {
        let fixture = format!("ghp_{}", "x".repeat(40));
        for status in [422, 500] {
            let raw = format!(
                "{{\"error\":\"merge_index_failed\",\"msg\":\"scan unavailable\\nretry later {fixture}\"}}\n{status}"
            );
            let error = http_response(raw.as_bytes(), "land").unwrap_err();
            assert!(!error.contains(&fixture), "diagnostic contains a token");
            assert!(error.contains("merge_index_failed"));
            assert!(error.contains("scan unavailable retry later"));
            assert!(!error.contains('\n'));
        }
    }

    #[test]
    fn a_spec_gate_refusal_keeps_what_is_missing() {
        for code in ["needs_spec", "unknown"] {
            let raw = format!(
                "{{\"error\":\"{code}\",\"msg\":\"demo:A: docs/specs/A.md is not on main\"}}\n409"
            );
            assert_eq!(
                http_response(raw.as_bytes(), "claim?fmt=json").unwrap_err(),
                format!("item_refused:{code}: demo:A: docs/specs/A.md is not on main")
            );
        }
        for (raw, route) in [("404", "claim?fmt=json"), ("409", "release?fmt=json")] {
            let raw = format!("{{\"error\":\"unknown\"}}\n{raw}");
            let error = http_response(raw.as_bytes(), route).unwrap_err();
            assert!(!error.starts_with("item_refused:"), "{error}");
        }
    }

    #[test]
    fn empty_http_error_is_classified_before_json_decode() {
        let error = http_response(EMPTY_HTTP_RESPONSE, "snapshot?fmt=json").unwrap_err();
        assert!(error.contains("keeper HTTP error"), "{error}");
        assert!(error.contains("route=snapshot"), "{error}");
        assert!(error.contains("status=503"), "{error}");
        assert!(error.contains("content_type=application/json"), "{error}");
        assert!(error.contains("body_bytes=0"), "{error}");
        assert!(error.contains("utc="), "{error}");
        assert!(!error.contains("invalid JSON"), "{error}");

        let error = http_response(NON_JSON_HTTP_RESPONSE, "snapshot?fmt=json").unwrap_err();
        assert!(error.contains("status=502"), "{error}");
        assert!(error.contains("body_bytes=8"), "{error}");
        assert!(!error.contains("not-json"), "{error}");
    }

    #[test]
    fn non_json_http_body_reports_parse_position_without_echoing_body() {
        let error = http_response(NON_JSON_SUCCESS_RESPONSE, "snapshot?fmt=json").unwrap_err();
        assert!(error.contains("route=snapshot"), "{error}");
        assert!(error.contains("status=200"), "{error}");
        assert!(error.contains("content_type=text/plain"), "{error}");
        assert!(error.contains("body_bytes=8"), "{error}");
        assert!(error.contains("line=1 column=2"), "{error}");
        assert!(!error.contains("not-json"), "{error}");
    }

    #[test]
    fn html_502_names_status_before_parsing_the_body() {
        let html = b"<html>Bad Gateway</html>\n502\ntext/html\n24\n";
        let error = http_response(html, "snapshot?fmt=json").unwrap_err();
        assert!(error.contains("status=502"), "{error}");
        assert!(error.contains("route=snapshot"), "{error}");
        assert!(error.contains("content_type=text/html"), "{error}");
        assert!(error.contains("body_bytes=24"), "{error}");
        assert!(
            !error.contains("invalid JSON") && !error.contains("Bad Gateway"),
            "{error}"
        );
    }

    #[test]
    fn empty_502_names_status_and_metadata_without_query_or_body() {
        let error =
            http_response(EMPTY_502_RESPONSE, "snapshot?fmt=json&secret=fixture").unwrap_err();
        assert!(error.contains("route=snapshot"), "{error}");
        assert!(error.contains("status=502"), "{error}");
        assert!(error.contains("utc="), "{error}");
        assert!(error.contains("content_type=text/html"), "{error}");
        assert!(error.contains("body_bytes=0"), "{error}");
        let utc = error
            .split(" utc=")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap();
        assert!(utc.ends_with('Z'), "{error}");
        assert!(!error.contains("secret"), "{error}");
        assert!(!error.contains("invalid JSON"), "{error}");
    }

    #[test]
    fn empty_204_requires_json_for_feeder_reads_and_writes() {
        for route in ["ready?fmt=json", "claim?fmt=json", "release?fmt=json"] {
            let error = http_response(EMPTY_204_RESPONSE, route).unwrap_err();
            assert!(error.contains("missing required JSON"), "{error}");
            assert!(error.contains("status=204"), "{error}");
            assert!(error.contains("body_bytes=0"), "{error}");
        }
    }
}

#[cfg(test)]
mod compression_tests;
