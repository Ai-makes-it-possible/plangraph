//! The lines a close pass prints: one per item, part, lane and pending deployment.
use serde_json::Value;
use std::fmt::Write as _;

/// Render the item-level reason of a deployment row.
pub(super) fn deployment_text(text: &mut String, row: &Value) {
    let age = row["age_hours"]
        .as_u64()
        .map_or_else(|| "?".into(), |n| format!("{n}h"));
    let label = match row["reason"].as_str() {
        None | Some("deploy_pending") => "deployment-pending",
        Some(reason) => reason,
    };
    let missing = row["missing"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(",");
    let _ = writeln!(
        text,
        "{label}\t{}\t{age}\t{missing}",
        row["key"].as_str().unwrap_or("?")
    );
}

/// One line for a part of an item that a merge delivered.
pub(super) fn part_text(text: &mut String, row: &Value) {
    let _ = writeln!(
        text,
        "merged-part\t{}\t{}\t{}",
        row["key"].as_str().unwrap_or("?"),
        row["pr"],
        row["merge_sha"].as_str().unwrap_or("?")
    );
}

/// The lines of one page of close results.
pub(super) fn page_text(text: &mut String, result: &Value) {
    let rows = |name: &str| result[name].as_array().into_iter().flatten();
    for (label, name) in [("closed", "closed"), ("would-close", "would_close")] {
        for row in rows(name) {
            let heads: Vec<&str> = row["prs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["head"].as_str())
                .collect();
            let _ = writeln!(
                text,
                "{label}\t{}\t{}{}",
                row["key"].as_str().unwrap_or("?"),
                heads.join(","),
                flagged(&row["flags"])
            );
            lane_text(text, row);
        }
    }
    for row in rows("parts") {
        part_text(text, row);
    }
    for row in rows("listed") {
        let _ = writeln!(
            text,
            "listed\t{}\t{}\t{}",
            row["key"].as_str().unwrap_or("?"),
            row["state"].as_str().unwrap_or("?"),
            row["reason"]
                .as_str()
                .unwrap_or("?")
                .replace(['\n', '\t'], " ")
        );
    }
}

/// `\tFLAGGED name: run ids; ...` for the flags a close stored (`seats_missing`), else nothing.
fn flagged(flags: &Value) -> String {
    let Some(flags) = flags.as_object().filter(|f| !f.is_empty()) else {
        return String::new();
    };
    let parts: Vec<String> = flags
        .iter()
        .map(|(name, flag)| {
            let runs: Vec<&str> = flag["run_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if runs.is_empty() {
                name.clone()
            } else {
                format!("{name}: {}", runs.join(","))
            }
        })
        .collect();
    format!("\tFLAGGED {}", parts.join("; "))
}

/// One `lane` line per lane of the row: item key, branch and the class Keeper read for it.
pub(super) fn lane_text(text: &mut String, row: &Value) {
    for lane in row["lanes"].as_array().into_iter().flatten() {
        let _ = writeln!(
            text,
            "lane\t{}\t{}\t{}",
            row["key"].as_str().unwrap_or("?"),
            lane["ref"].as_str().unwrap_or("?"),
            lane["class"].as_str().unwrap_or("?")
        );
    }
}

#[cfg(test)]
mod tests {
    /// The manual and scheduled text name each lane under its row.
    #[test]
    fn a_page_prints_the_lanes_of_closed_and_would_close_rows() {
        let lanes = serde_json::json!([{"ref":"lane/a","class":"superseded"}]);
        let page = serde_json::json!({
            "closed":[{"key":"demo:A","lanes":lanes}],
            "would_close":[{"key":"demo:B","lanes":lanes}],
        });
        let mut text = String::new();
        super::page_text(&mut text, &page);
        assert_eq!(
            text,
            "closed\tdemo:A\t\nlane\tdemo:A\tlane/a\tsuperseded\n\
             would-close\tdemo:B\t\nlane\tdemo:B\tlane/a\tsuperseded\n"
        );
    }
}
