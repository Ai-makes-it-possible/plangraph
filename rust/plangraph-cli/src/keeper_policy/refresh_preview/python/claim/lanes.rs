//! Resolve feeder names in the Keeper's direct and indexed work views.

use super::{lookup, put, Object, Python, Result};
use pg_worker_core::feeder::lane::{self, ItemMatch};
use serde_json::Value;

/// Keep only the feeder lanes of the exact item, including closed PR evidence.
pub(super) fn scope_work(
    py: &Python,
    store: &Object<'_>,
    key: &str,
    work: &Object<'_>,
) -> Result<()> {
    for field in ["lanes", "closed_pr_lanes"] {
        let Some(rows) = lookup(py, work, field)?.decode_json::<Option<Vec<Value>>>()? else {
            continue;
        };
        let count = rows.len();
        let mut kept = Vec::with_capacity(count);
        for row in rows {
            let branch = row
                .as_str()
                .or_else(|| row.get("branch").and_then(Value::as_str));
            let needed = match branch.and_then(lane::feeder_slug) {
                None => true,
                Some(slug) => match lane::match_item(slug, key) {
                    Some(ItemMatch::Exact) => true,
                    Some(ItemMatch::Pick(full)) => !exact_item_exists(py, store, key, full)?,
                    None => false,
                },
            };
            if needed {
                kept.push(row);
            }
        }
        if kept.len() != count {
            put(py, work, field, &py.json(&kept)?)?;
        }
    }
    Ok(())
}

/// Ask the current store for the complete key before treating its tail as a pick suffix.
fn exact_item_exists(py: &Python, store: &Object<'_>, key: &str, full: &str) -> Result<bool> {
    let Some((project, _)) = key.rsplit_once(':') else {
        return Ok(false);
    };
    let exact = lane::qualified_key(key, full).to_ascii_lowercase();
    let args = py.arguments(&[&py.text(project)?, &py.text(&exact)?])?;
    store
        .attr("conn")?
        .method(
            "execute",
            &[
                &py.text("SELECT 1 FROM items WHERE project=? AND lower(key)=? LIMIT 1")?,
                &args,
            ],
        )?
        .method("fetchone", &[])?
        .truth()
}
