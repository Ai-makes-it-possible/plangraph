//! The finish reason of a Claude harness run, read from the harness's own stream kept with the run.
//!
//! A run counts as finished when its last `result` event succeeded, says `end_turn` or `stop`,
//! names no other terminal reason, and every stop reason the stream names before it (the last
//! assistant message, the last `message_delta`) agrees. A missing result, an error result,
//! `max_tokens`, a safety stop, a disagreeing message or any event after the result stays unset.
//! `refresh` sets it in the record of a stored review run from that run's own `claude-stream.jsonl`.
use pg_worker_core::run::record_io::atomic_write_private;
use serde_json::{json, Value};
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The reasons that mean "the model finished its answer".
const DONE: [&str; 2] = ["end_turn", "stop"];
/// The name of the raw stream next to a run's `live.log`.
const RAW_NAME: &str = "claude-stream.jsonl";
/// A stream larger than this is never read (the spawner keeps at most 8 MiB).
const READ_LIMIT: u64 = 16 * 1024 * 1024;

/// The finish reason of a complete, successful Claude stream, else `None`.
pub fn finish_reason(stream: &str) -> Option<&'static str> {
    let mut last_delta: Option<String> = None;
    let mut last_assistant: Option<String> = None;
    let mut result: Option<Value> = None;
    for line in stream.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match event["type"].as_str() {
            Some("stream_event") if event["event"]["type"] == "message_delta" => {
                last_delta = event["event"]["delta"]["stop_reason"]
                    .as_str()
                    .map(str::to_owned);
                result = None;
            }
            Some("assistant") => {
                last_assistant = event["message"]["stop_reason"].as_str().map(str::to_owned);
                result = None;
            }
            Some("stream_event" | "user") => result = None,
            Some("result") => result = Some(event),
            _ => {}
        }
    }
    let result = result?;
    if result["subtype"] != "success"
        || result["is_error"] != false
        || result["safety_stops"].as_f64().is_some_and(|n| n > 0.0)
        || result["terminal_reason"]
            .as_str()
            .is_some_and(|r| r != "completed")
    {
        return None;
    }
    let reason = result["stop_reason"].as_str()?;
    let done = DONE.iter().find(|done| **done == reason)?;
    let agrees = |other: &Option<String>| other.as_deref().is_none_or(|o| o == reason);
    (agrees(&last_delta) && agrees(&last_assistant)).then_some(*done)
}

/// What `refresh` decided for one run.
#[derive(Debug, PartialEq)]
pub struct Row {
    pub run_id: String,
    pub action: String,
    pub item_key: String,
    pub writers: String,
}

/// A regular file that is not a link, owned by the same user as the record beside it.
fn own_regular(path: &Path, owner: u32) -> Option<std::fs::Metadata> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    (meta.is_file() && meta.uid() == owner).then_some(meta)
}

/// Decide, and with `apply` write, the finish reason of one stored run directory.
fn refresh_run(dir: &Path, apply: bool) -> Row {
    let run_id = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut row = Row {
        run_id: run_id.clone(),
        action: String::new(),
        item_key: String::new(),
        writers: String::new(),
    };
    let skip = |row: Row, why: &str| Row {
        action: format!("skip: {why}"),
        ..row
    };
    let record_path = dir.join("record.json");
    let dir_meta = std::fs::symlink_metadata(dir);
    if !dir_meta.as_ref().is_ok_and(|m| m.is_dir()) {
        return skip(row, "run directory is not a plain directory");
    }
    let Some(record_meta) = own_regular(&record_path, dir_meta.unwrap().uid()) else {
        return skip(row, "no plain record.json");
    };
    let Ok(record) = std::fs::read(&record_path)
        .map_err(|_| ())
        .and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|_| ()))
    else {
        return skip(row, "record unreadable");
    };
    row.item_key = record["item_key"].as_str().unwrap_or_default().to_owned();
    row.writers = record["given_writer_families"].to_string();
    let claude = record["chosen_leg"]["harness"] == "claude";
    let events = record["events"].as_array().cloned().unwrap_or_default();
    let rendered = events
        .iter()
        .any(|e| e["event"] == "claude_stream_rendered" && e["raw"] == RAW_NAME);
    if record["run_id"].as_str() != Some(run_id.as_str())
        || record["role"] != "review"
        || record["status"] != "completed"
        || record["exit_code"].as_i64() != Some(0)
        || !claude
        || !rendered
    {
        return skip(
            row,
            "not a completed Claude review run that kept its stream",
        );
    }
    if record["finish_reason"].as_str().is_some() {
        return skip(row, "finish_reason already set");
    }
    let stream_path = dir.join(RAW_NAME);
    let Some(stream_meta) =
        own_regular(&stream_path, record_meta.uid()).filter(|m| m.len() <= READ_LIMIT)
    else {
        return skip(row, "stream missing, foreign, linked or too large");
    };
    let _ = stream_meta;
    let Ok(stream) = std::fs::read_to_string(&stream_path) else {
        return skip(row, "stream unreadable");
    };
    let Some(finish) = finish_reason(&stream) else {
        return skip(row, "stream does not show a finished successful run");
    };
    if !apply {
        return Row {
            action: format!("would set {finish}"),
            ..row
        };
    }
    // Re-read under the record lock so a concurrent save is not overwritten.
    let _lock = pg_worker_core::lockfile::lock_private(
        &dir.join("record.json.lock"),
        std::time::Duration::from_secs(5),
    );
    let Ok(mut record) = std::fs::read(&record_path)
        .map_err(|_| ())
        .and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|_| ()))
    else {
        return skip(row, "record unreadable");
    };
    if record["finish_reason"].as_str().is_some() {
        return skip(row, "finish_reason already set");
    }
    record["finish_reason"] = json!(finish);
    if record["completion"].is_object() {
        record["completion"]["finish_reason"] = json!(finish);
    }
    if let Some(events) = record["events"].as_array_mut() {
        events.push(
            json!({"event":"finish_reason_from_stream","source":RAW_NAME,"finish_reason":finish}),
        );
    }
    let bytes = serde_json::to_vec_pretty(&record).unwrap_or_default();
    match atomic_write_private(&record_path, &bytes) {
        Ok(()) => Row {
            action: format!("set {finish}"),
            ..row
        },
        Err(error) => skip(row, &format!("write failed: {error}")),
    }
}

/// Set the finish reason of one finished Claude review run when its kept stream proves it.
/// Returns true when the record now carries a reason it did not carry before.
pub fn refresh_one(dir: &Path) -> bool {
    refresh_run(dir, true).action.starts_with("set ")
}

/// Run directories to look at: the named ones, or every directory under `state/runs`.
fn run_dirs(state: &Path, ids: &[String]) -> Vec<PathBuf> {
    let runs = state.join("runs");
    if !ids.is_empty() {
        return ids.iter().map(|id| runs.join(id)).collect();
    }
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&runs)
        .map(|rows| rows.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    dirs.sort();
    dirs
}

/// Decide, and with `apply` write, the finish reason of each stored review run.
pub fn refresh(state: &Path, ids: &[String], apply: bool) -> Vec<Row> {
    run_dirs(state, ids)
        .iter()
        .map(|dir| refresh_run(dir, apply))
        .collect()
}

/// `claude-finish [stream]`: read a Claude stream on stdin, print the finish reason, exit 1 without one.
/// `claude-finish refresh [--apply] [--state DIR] [RUN_ID...]`: set it in stored review records.
pub fn run(args: &[String]) -> i32 {
    if args.first().map(String::as_str) != Some("refresh") {
        let mut stream = String::new();
        if std::io::Read::read_to_string(&mut std::io::stdin(), &mut stream).is_err() {
            return 2;
        }
        return match finish_reason(&stream) {
            Some(reason) => {
                let _ = writeln!(std::io::stdout(), "{reason}");
                0
            }
            None => 1,
        };
    }
    let (mut apply, mut state, mut ids) = (false, None, Vec::new());
    let mut rest = args[1..].iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--apply" => apply = true,
            "--state" => state = rest.next().map(PathBuf::from),
            id => ids.push(id.to_owned()),
        }
    }
    let state = state.unwrap_or_else(crate::session::round_state::spawn_state_dir);
    let rows = refresh(&state, &ids, apply);
    let mut out = std::io::stdout().lock();
    for row in &rows {
        let _ = writeln!(
            out,
            "{}\t{}\t{}\t{}",
            row.run_id, row.action, row.item_key, row.writers
        );
    }
    let set = rows
        .iter()
        .filter(|r| r.action.starts_with("set ") || r.action.starts_with("would set "))
        .count();
    let _ = writeln!(
        out,
        "# {} run(s) looked at, {set} with a finish reason from their stream",
        rows.len()
    );
    0
}
