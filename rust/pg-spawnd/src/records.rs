//! Read shared records; refresh native overflow through its Python owner.
//! Python watchdog/bad-records.json diagnostics remain unported; malformed rows are skipped.
use crate::errors::ToolError;
use pg_worker_core::run::record::{run_dir, valid_run_id};
use serde_json::{json, Value};
use std::{io, path::Path, time::Duration};

#[path = "records_inventory.rs"]
mod inventory;
#[path = "records_reap.rs"]
mod reap;
pub(crate) use inventory::{
    checked_runs, idle_for_restart, list_runs, read_open_runs, reconcile_supervisors,
    run_record_paths, unbuilt_writers,
};
#[path = "reconcile_supervisors.rs"]
mod supervisors;

pub(crate) fn valid_item(value: &str) -> bool {
    pg_spawnd::lane_guard::valid_key(value)
}

/// Keep the card's writer artifact paths on the run, including early refusals.
pub(crate) fn bind_writer_paths(record: &mut Value, card: &Value) {
    for field in ["writer_status_path", "writer_slices_path"] {
        if let Some(path) = card[field].as_str() {
            record[field] = json!(path);
        }
    }
}

/// Reject the whole list if any key is invalid so a malformed card cannot name a partial batch.
fn batch_members(card: &Value) -> Option<Vec<Value>> {
    let keys = card["item_keys"].as_array()?;
    if keys.is_empty()
        || keys.len() > pg_spawnd::lane_guard::MAX_KEYS
        || !keys.iter().all(|key| key.as_str().is_some_and(valid_item))
    {
        return None;
    }
    let mut members = Vec::new();
    for key in keys {
        if !members.contains(key) {
            members.push(key.clone());
        }
    }
    Some(members)
}

pub(crate) fn annotate_item(base: &mut Value, card: &Value, events: &mut Vec<Value>) {
    let item = [&card["item_key"], &card["item"]]
        .into_iter()
        .find(|v| !v.is_null() && v.as_str() != Some(""))
        .cloned()
        .or_else(|| {
            std::env::var("PLANGRAPH_SPAWN_ITEM")
                .ok()
                .filter(|s| !s.is_empty())
                .map(Value::String)
        });
    base["item_key"] = match item {
        Some(Value::String(s)) if valid_item(&s) => json!(s),
        Some(_) => {
            if base.get("warnings").is_none() {
                base["warnings"] = json!([]);
            }
            base["warnings"]
                .as_array_mut()
                .unwrap()
                .push(json!("invalid item_key; stored as null"));
            Value::Null
        }
        None => Value::Null,
    };
    // Every role keeps the batch roster: lane_guard::record_keys reads it for writers too.
    if let Some(members) = batch_members(card) {
        base["item_keys"] = Value::Array(members);
    }
    let missing = json!({"event":"seat_item_missing","level":"warning"});
    if base["item_key"].is_null()
        && matches!(base["role"].as_str(), Some("review" | "judge"))
        && !events.contains(&missing)
    {
        events.push(missing);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn fresh_claude_review(stream: Option<&str>) -> tempfile::TempDir {
        let state = tempfile::tempdir().unwrap();
        let dir = state.path().join("runs/run-aaaa");
        std::fs::create_dir_all(&dir).unwrap();
        let record = json!({
            "run_id": "run-aaaa", "role": "review", "status": "completed", "exit_code": 0,
            "chosen_leg": {"harness": "claude"},
            "events": [{"event": "claude_stream_rendered", "raw": "claude-stream.jsonl"}],
            "completion": {"run_id": "run-aaaa"}
        });
        std::fs::write(dir.join("record.json"), record.to_string()).unwrap();
        if let Some(stream) = stream {
            std::fs::write(dir.join("claude-stream.jsonl"), stream).unwrap();
        }
        state
    }

    fn read_fresh(state: &tempfile::TempDir) -> Value {
        match read_local_record(state.path(), "run-aaaa") {
            Ok(record) => record,
            Err(error) => panic!("{}", error.into_error_data().message),
        }
    }

    #[test]
    fn a_fresh_claude_review_run_reads_as_finished_without_a_hand_step() {
        let stream = include_str!("../../worker-core/tests/fixtures/claude/claude-text-run.jsonl");
        let state = fresh_claude_review(Some(stream));
        let record = read_fresh(&state);
        assert_eq!(record["finish_reason"], "end_turn");
        assert_eq!(record["completion"]["finish_reason"], "end_turn");
        let saved = read_fresh(&state);
        assert_eq!(saved["events"].as_array().unwrap().len(), 2, "{saved}");
    }

    #[test]
    fn a_fresh_claude_review_run_without_proof_in_its_stream_stays_unset() {
        for stream in [None, Some("{\"type\":\"system\"}\n")] {
            let state = fresh_claude_review(stream);
            let record = read_fresh(&state);
            assert!(record["finish_reason"].is_null(), "{record}");
        }
    }

    #[test]
    fn batch_fix_mcp_receipt_does_not_report_base_as_output() {
        let state = Path::new("fixture-state");
        for record in [
            json!({"base_sha":"base"}),
            json!({"run_worktree":{"base_sha":"base"}}),
        ] {
            let receipt: Value = serde_json::from_str(&mcp_run_text(record, state, false)).unwrap();
            assert!(receipt.get("head_sha").is_none(), "{receipt}");
        }
    }

    #[test]
    fn mcp_status_list_stays_within_receipt_line_limit() {
        let job_ids: Vec<_> = (0..24).map(|index| format!("job-{index}")).collect();
        let jobs: Vec<_> = job_ids
            .iter()
            .map(|id| json!({"job_id": id, "status": "running", "stdout": "fixture output"}))
            .collect();
        let state = Path::new("fixture-state");
        let record = json!({"jobs": jobs});

        let compact = mcp_run_text(record.clone(), state, false);
        let verbose = mcp_run_text(record.clone(), state, true);
        assert!(compact.lines().count() <= 40);
        assert!(verbose.lines().count() > 40);
        assert_eq!(serde_json::from_str::<Value>(&verbose).unwrap(), record);
        let compact: Value = serde_json::from_str(&compact).unwrap();
        let expected: Vec<_> = job_ids
            .iter()
            .map(|id| json!({"job_id": id, "status": "running"}))
            .collect();
        assert_eq!(compact["jobs"], json!(expected));
    }

    #[test]
    fn batch_item_members_are_ordered_deduplicated_and_all_valid() {
        for (keys, expected) in [
            (
                json!(["demo:B", "demo:A", "demo:B"]),
                json!(["demo:B", "demo:A"]),
            ),
            (json!(["demo:A", "invalid"]), Value::Null),
            (json!(["demo:A", 7]), Value::Null),
            (json!("demo:A"), Value::Null),
            (json!(vec!["demo:A"; 51]), Value::Null),
        ] {
            for role in ["review", "implement"] {
                let card = json!({"item_key": "demo:A", "item_keys": keys});
                let mut record = json!({"role": role});
                annotate_item(&mut record, &card, &mut vec![]);
                assert_eq!(record["item_key"], "demo:A");
                assert_eq!(record["item_keys"], expected, "{role} {keys}");
            }
        }
    }

    #[test]
    fn record_item_key_shape() {
        for key in [
            "plangraph:D-5047".to_owned(),
            "plan.graph-1_test:D-5047.part_2:review".to_owned(),
            format!("p:{}", "x".repeat(180)),
            format!("{}:{}", "p".repeat(19), "x".repeat(180)),
        ] {
            assert!(valid_item(&key), "{key}");
        }
        for key in [
            "garbage".to_owned(),
            ":x".to_owned(),
            "plangraph:".to_owned(),
            "".to_owned(),
            "bad/item".to_owned(),
            "plangraph:D-5047\n".to_owned(),
            "plangraph:D 5047".to_owned(),
            "plängraph:D-5047".to_owned(),
            "plangraph:D-５０４７".to_owned(),
            format!("p:{}", "x".repeat(181)),
            format!("{}:{}", "p".repeat(20), "x".repeat(180)),
        ] {
            assert!(!valid_item(&key), "{key}");
        }
    }

    #[test]
    fn guarded_open_rejects_fifo_without_blocking() {
        let dir = std::env::temp_dir().join(pg_worker_core::run::record::new_run_id());
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("record.json");
        let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(open_record(&path).is_err());
        });
        let result = receive.recv_timeout(std::time::Duration::from_secs(2));
        std::fs::remove_dir_all(dir).unwrap();
        assert!(result.unwrap());
    }

    #[test]
    fn guarded_open_rejects_symlink_and_accepts_regular() {
        let dir = std::env::temp_dir().join(pg_worker_core::run::record::new_run_id());
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("record.json");
        std::fs::write(&path, b"{}").unwrap();
        assert!(open_record(&path).is_ok());
        let link = dir.join("link.json");
        std::os::unix::fs::symlink(path, &link).unwrap();
        let rejected = open_record(&link).is_err();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(rejected);
    }
}

pub(crate) use pg_spawnd::record_file::open_record;

pub(crate) fn read_record_file(path: &Path) -> Result<Value, ToolError> {
    use pg_spawnd::record_file::{read_json, ReadError};
    read_json(path).map_err(|error| match error {
        ReadError::Missing => ToolError::Value("unknown run id".into()),
        ReadError::Invalid => ToolError::Value("invalid run record".into()),
    })
}

pub(crate) fn read_record(state: &Path, run_id: &Value) -> Result<Value, ToolError> {
    let id = run_id
        .as_str()
        .filter(|id| valid_run_id(id))
        .ok_or_else(|| ToolError::Value("unknown run id".into()))?;
    let record = read_local_record(state, id)?;
    if has_remote_receipt(&record) && (record["status"] == "running" || record["ended"].is_null()) {
        return crate::placement::owner_control(state, &record, "result");
    }
    Ok(record)
}

/// Save a new receipt under the record lock, keeping any already published record.
pub(crate) fn save_initial_receipt(
    state: &Path,
    directory: &Path,
    record: &Value,
    budget: Duration,
) -> io::Result<Value> {
    use pg_worker_core::lockfile::{lock_private, LockError};
    use pg_worker_core::run::{
        lifecycle,
        record_file::{read_json, ReadError},
        record_io::ensure_private_dir,
    };
    let path = directory.join("record.json");
    ensure_private_dir(directory)?;
    let _lock =
        lock_private(&directory.join("record.json.lock"), budget).map_err(|error| match error {
            LockError::Timeout => io::Error::new(io::ErrorKind::TimedOut, error),
            LockError::Io(error) => error,
        })?;
    lifecycle::recover(state)?;
    match read_json(&path) {
        Ok(saved) => Ok(saved),
        Err(ReadError::Missing) => {
            lifecycle::publish(state, &path, record)?;
            Ok(record.clone())
        }
        Err(ReadError::Invalid) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid run record",
        )),
    }
}

/// Runs whose full result is fetched by the overflow adapter.
pub(crate) fn has_remote_receipt(record: &Value) -> bool {
    record["overflow_remote"] == true
        && (record["run_kind"] == "native-codex"
            || matches!(record["role"].as_str(), Some("review" | "check"))
            || record["placed_checkout"].is_string())
}

/// Refresh a local record without contacting the owner of a remote receipt.
pub(crate) fn read_local_record(state: &Path, id: &str) -> Result<Value, ToolError> {
    let path = run_dir(state, id)
        .map_err(|_| ToolError::Value("unknown run id".into()))?
        .join("record.json");
    read_local_record_at(state, &path)
}

/// Read and reconcile one local record during a streaming scan.
pub(crate) fn read_local_record_at(state: &Path, path: &Path) -> Result<Value, ToolError> {
    let mut record = read_record_file(path)?;
    // A finished Claude review run gets its finish reason from its own kept stream when it is
    // first read, so no hand step is needed for it to count as finished.
    if record["role"] == "review"
        && record["status"] == "completed"
        && record["finish_reason"].is_null()
        && record["chosen_leg"]["harness"] == "claude"
        && path
            .parent()
            .is_some_and(pg_spawnd::claude_finish::refresh_one)
    {
        record = read_record_file(path)?;
    }
    Ok(supervisors::refresh(state, path, record))
}

/// Probe a queued supervisor without changing its status or claiming its queue.
pub(crate) fn supervisor_gone(record: &Value) -> bool {
    supervisors::gone(record).is_some()
}

/// Give a shell command that waits in the same state as the registered run.
pub(crate) fn wait_command(state: &Path, run: &str) -> String {
    let state = state.to_string_lossy().replace('\'', "'\\''");
    format!("plangraph-spawn --state '{state}' wait {run}")
}

/// Render an MCP receipt without including the route plan or model output.
fn mcp_receipt(record: &Value, state: &Path) -> Value {
    let mut receipt = serde_json::Map::new();
    let fields = [
        ("run_id", &record["run_id"]),
        ("job_id", &record["job_id"]),
        ("status", &record["status"]),
        ("host", &record["host"]),
        ("leg", &record["chosen_leg"]["id"]),
        ("head_sha", &record["final_head"]),
        (
            "reason",
            if record["registration_starter_pid"].is_u64() && record["error"].is_string() {
                &record["error"]
            } else {
                &record["reason"]
            },
        ),
        ("fetch_cmd", &record["fetch_cmd"]),
        ("seat_group", &record["seat_group"]),
    ];
    for (key, value) in fields.into_iter().chain([
        ("leg", &record["completion"]["leg"]),
        ("leg", &record["plan"]["first_leg"]["id"]),
        ("head_sha", &record["completion"]["head_sha"]),
        ("head_sha", &record["head_sha"]),
        ("reason", &record["error"]),
        ("reason", &record["placement"]["reason"]),
    ]) {
        if let Some(value) = value.as_str().filter(|value| !value.is_empty()) {
            receipt
                .entry(key)
                .or_insert_with(|| Value::String(value.chars().take(2048).collect()));
        }
    }
    if let Some(id) = record["run_id"].as_str().filter(|id| valid_run_id(id)) {
        receipt.insert("wait_cmd".into(), json!(wait_command(state, id)));
        receipt.insert(
            "record_path".into(),
            serde_json::json!(state.join("runs").join(id).join("record.json")),
        );
    }
    if let Some(seats) = record["seats"]
        .as_array()
        .or_else(|| record["writers"].as_array())
    {
        let ids: Vec<_> = seats
            .iter()
            .filter_map(|row| row["run_id"].as_str())
            .collect();
        receipt.insert("run_ids".into(), serde_json::json!(ids));
    }
    if let Some(jobs) = record["jobs"].as_array() {
        receipt.insert(
            "jobs".into(),
            serde_json::json!(jobs
                .iter()
                .map(|row| mcp_receipt(row, state))
                .collect::<Vec<_>>()),
        );
    }
    Value::Object(receipt)
}

/// Encode full records on request, with a 40-line ceiling for compact receipts.
pub(crate) fn mcp_run_text(payload: Value, state: &Path, verbose: bool) -> String {
    let record = if verbose {
        payload
    } else {
        mcp_receipt(&payload, state)
    };
    let pretty = serde_json::to_string_pretty(&record).expect("JSON value");
    if !verbose && pretty.lines().count() > 40 {
        record.to_string()
    } else {
        pretty
    }
}
