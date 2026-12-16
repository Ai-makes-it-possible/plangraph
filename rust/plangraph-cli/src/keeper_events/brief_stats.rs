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
    let count = sizes.len();
    let (median, p90) = summarize_sizes(&mut sizes);
    Ok(format!(
        "open items: {count}\nmedian brief: {median} chars (~{} tokens)\np90 brief: {p90} chars (~{} tokens)\n",
        median / 4, p90 / 4
    ))
}

/// Sort brief lengths and return the integer median and nearest-rank p90.
fn summarize_sizes(sizes: &mut [usize]) -> (usize, usize) {
    let count = sizes.len();
    if count == 0 {
        return (0, 0);
    }
    sizes.sort_unstable();
    let lower = sizes[(count - 1) / 2];
    (
        lower + (sizes[count / 2] - lower) / 2,
        sizes[count - 1 - count / 10],
    )
}

#[cfg(test)]
mod tests {
    use super::summarize_sizes;

    #[test]
    fn brief_size_summary_covers_even_medians_and_p90_rank_boundaries() {
        assert_eq!(summarize_sizes(&mut []), (0, 0));
        assert_eq!(summarize_sizes(&mut [7, 2]), (4, 7));
        assert_eq!(
            summarize_sizes(&mut [100, 80, 40, 8, 10, 26, 22, 18, 12, 4]),
            (20, 80)
        );
        assert_eq!(
            summarize_sizes(&mut [100, 80, 40, 8, 10, 26, 22, 18, 12, 4, 120]),
            (22, 100)
        );
    }
}
