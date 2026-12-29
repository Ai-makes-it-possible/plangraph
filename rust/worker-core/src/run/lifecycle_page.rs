//! Bounded owner journal reads with the current writer chain receipts.
use super::*;

// The SSH client bounds the serialized answer at 1 MiB. Leave room for the envelope.
const PAGE_BYTES: usize = 1024 * 1024 - 256;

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
    let mut rows: Vec<Value> = Vec::new();
    let mut chains = std::collections::BTreeMap::new();
    let mut bytes = 128;
    while cursor < end {
        let seq = cursor + 1;
        let entry = journal
            .row(seq)?
            .ok_or_else(|| invalid("missing lifecycle entry"))?;
        let mut row = projection(&entry.record);
        row["seq"] = json!(seq);
        let identity = &entry.record["run_id"];
        let run = identity.as_str().filter(|id| valid_run_id(id));
        let previous = run.and_then(|run| chains.get(run).copied());
        if let Some(run) = run.filter(|_| previous.is_none()) {
            let controller = super::super::review_signal::is_origin_copy(&entry.record);
            let chain = super::super::chain_record::owned(state, run, controller);
            if !chain.is_empty() {
                row["chain"] = Value::Object(chain);
            }
        }
        if rows.is_empty() && serde_json::to_vec(&row)?.len() + bytes + 1 > PAGE_BYTES {
            // Older records can contain arbitrarily long diagnostic lists.
            let fields = row.as_object_mut().unwrap();
            for key in ["attempts", "native_review_rounds", "review_terminal"] {
                fields.remove(key);
            }
        }
        let size = serde_json::to_vec(&row)?.len() + 1;
        if bytes + size > PAGE_BYTES {
            break;
        }
        if let Some(index) = previous {
            let last: &mut Value = &mut rows[index];
            if let Some(chain) = last.as_object_mut().unwrap().remove("chain") {
                row["chain"] = chain;
            }
        }
        if let Some(run) = run {
            chains.insert(run.to_owned(), rows.len());
        }
        bytes += size;
        cursor = seq;
        rows.push(row);
    }
    Ok(
        json!({"rows": rows, "next_cursor": cursor, "more": cursor < published,
        "review_projection": 1}),
    )
}
