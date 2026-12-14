//! Read-only validation of a JSON definition batch by Keeper.

use crate::ci_watch::keeper;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// Validate a create batch and render the Keeper's checked keys or their count.
pub fn run(env: &BTreeMap<String, String>, args: &[String]) -> i32 {
    let (args, json) = match args.split_last() {
        Some((flag, rest)) if flag == "--json" => (rest, true),
        _ => (args, false),
    };
    let result = match args {
        [check, file, path] if check == "--check" && file == "--file" => {
            validate(env, Path::new(path))
        }
        [file, path, check] if check == "--check" && file == "--file" => {
            validate(env, Path::new(path))
        }
        _ => Err("usage: plangraph keeper define --check --file FILE [--json]".into()),
    };
    match result {
        Ok(keys) if json => {
            println!("{}", serde_json::json!({"checked": keys}));
            0
        }
        Ok(keys) => {
            println!("checked {} item(s)", keys.len());
            0
        }
        Err(error) => {
            eprintln!("{error}");
            2
        }
    }
}

/// Read a definitions file or the normalized create batch piped in by the pg CLI.
fn validate(env: &BTreeMap<String, String>, path: &Path) -> Result<Vec<String>, String> {
    let input = if path == Path::new("-") {
        std::io::read_to_string(std::io::stdin())
    } else {
        std::fs::read_to_string(path)
    }
    .map_err(|error| format!("read definitions: {error}"))?;
    let payload: Value =
        serde_json::from_str(&input).map_err(|error| format!("parse definitions: {error}"))?;
    let items = payload
        .as_array()
        .or_else(|| payload["items"].as_array())
        .ok_or("definitions must be an array or an object containing an items array")?;
    if path.file_name().is_some_and(|name| name == "slices.json") {
        for (index, item) in items.iter().enumerate() {
            if item["slice_parent"].is_null() {
                return Err(format!(
                    "item {}: slices.json entries require slice_parent",
                    index + 1
                ));
            }
        }
    }
    keeper::http(env)?.check_items(items)
}
