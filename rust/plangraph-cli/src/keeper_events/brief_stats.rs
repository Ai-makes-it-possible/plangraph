use super::{request_error, Client};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Snapshot {
    items: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    key: String,
    state: String,
}

/// Measure the published brief text for each open item visible to the configured Keeper principal.
pub fn brief_stats(env: &BTreeMap<String, String>) -> Result<String, String> {
    let keeper = Client::new(env)?;
    let snapshot: Snapshot = keeper.get("v1/snapshot?fmt=json")?;
    let mut sizes = Vec::new();
    for item in snapshot
        .items
        .into_iter()
        .filter(|item| item.state == "open")
    {
        let text = keeper
            .request("v1/show")
            .query("key", &item.key)
            .query("brief", "1")
            .query("fmt", "text")
            .call()
            .map_err(request_error)?
            .body_mut()
            .read_to_string()
            .map_err(|_| "invalid keeper brief")?;
        sizes.push(text.chars().count());
    }
    sizes.sort_unstable();
    let count = sizes.len();
    let (median, p90) = if count == 0 {
        (0, 0)
    } else {
        let lower = sizes[(count - 1) / 2];
        (
            lower + (sizes[count / 2] - lower) / 2,
            sizes[count - 1 - count / 10],
        )
    };
    Ok(format!(
        "open items: {count}\nmedian brief: {median} chars (~{} tokens)\np90 brief: {p90} chars (~{} tokens)\n",
        median / 4, p90 / 4
    ))
}
