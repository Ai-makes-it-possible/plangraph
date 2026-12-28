//! Bounded owner journal reads with the current writer chain receipts.
use super::*;

/// Read a contiguous page from the local run journal.
pub fn page(state: &Path, mut cursor: u64) -> io::Result<Value> {
    if !state.join("run-lifecycle").exists() && cursor == 0 {
        return Ok(json!({"rows": [], "next_cursor": 0, "more": false, "review_projection": 1}));
    }
    let journal = Journal::open(state)?;
    let published = journal.recover()?;
    if cursor > published {
        return Err(invalid("lifecycle cursor is ahead of this host"));
    }
    let end = published.min(cursor.saturating_add(PAGE_SIZE));
    let mut rows = Vec::new();
    while cursor < end {
        cursor += 1;
        let entry = journal
            .row(cursor)?
            .ok_or_else(|| invalid("missing lifecycle entry"))?;
        let mut row = projection(&entry.record);
        // A launcher may have committed the release receipt before either process
        // published the next journal snapshot.
        let awaiting_start = row["phase"] == "queued" && row["status"] == "running";
        let ended_without_mark = row["phase"] == "ended"
            && row["ended"].is_number()
            && row["supervisor_started"] != true;
        if (awaiting_start || ended_without_mark)
            && row["role"] == "implement"
            && row["run_kind"] == "native-codex"
            && entry.record["registration_starter_pid"].is_u64()
            && entry.record["supervisor_pid"].is_u64()
            && (entry.record["supervisor_pid"] != entry.record["registration_starter_pid"]
                || entry.record["supervisor_pid_start"]
                    != entry.record["registration_starter_start"])
            && native_handoff_released(&state.join(&entry.path))
        {
            if awaiting_start {
                row["phase"] = json!("started");
            }
            row["supervisor_started"] = json!(true);
        }
        if let Some(run) = row["run_id"].as_str().filter(|id| valid_run_id(id)) {
            let controller = super::super::review_signal::is_origin_copy(&entry.record);
            let chain = super::super::chain_record::owned(state, run, controller);
            if !chain.is_empty() {
                row["chain"] = Value::Object(chain);
            }
        }
        row["seq"] = json!(cursor);
        rows.push(row);
    }
    Ok(
        json!({"rows": rows, "next_cursor": cursor, "more": cursor < published,
        "review_projection": 1}),
    )
}
