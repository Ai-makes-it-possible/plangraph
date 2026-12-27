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
        use super::super::chain_record;
        let mut row = if entry.path.is_some() {
            let mut row = projection(&entry.record);
            if let Some(run) = row["run_id"].as_str().filter(|id| valid_run_id(id)) {
                let controller = super::super::review_signal::is_origin_copy(&entry.record);
                let chain = chain_record::owned(state, run, controller);
                if !chain.is_empty() {
                    row["chain"] = Value::Object(chain);
                }
            }
            row
        } else {
            let mut row = entry.record;
            let chain = chain_record::announced(state, &row);
            row["chain"] = Value::Object(chain);
            row
        };
        row["seq"] = json!(cursor);
        rows.push(row);
    }
    Ok(
        json!({"rows": rows, "next_cursor": cursor, "more": cursor < published,
        "review_projection": 1}),
    )
}
