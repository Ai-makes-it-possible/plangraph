//! Print the lanes of a closed item with the class the Keeper read for each.
use serde_json::Value;
use std::fmt::Write as _;

/// One `lane` line per lane of the row: item key, branch and class.
pub(super) fn write(text: &mut String, row: &Value) {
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
