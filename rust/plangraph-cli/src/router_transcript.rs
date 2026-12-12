//! Search user turns and report the exact scope of a completed transcript search.
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader};

const NEEDLES: &str = "not found; needles tried: ";
const TRANSCRIPTS: &str = "; transcripts: ";

/// Fold case and treat runs of hyphens, underscores and whitespace as one separator.
fn normalize(text: &str) -> String {
    text.split(|ch: char| ch == '-' || ch == '_' || ch.is_whitespace())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Recognize the scanner's absence line and require both lists to name inputs.
pub(super) fn has_absence_scope(report: &str) -> bool {
    let Some(lists) = report.strip_prefix(NEEDLES) else {
        return false;
    };
    let mut values = serde_json::Deserializer::from_str(lists).into_iter::<Vec<String>>();
    let Some(Ok(needles)) = values.next() else {
        return false;
    };
    let paths = lists[values.byte_offset()..]
        .strip_prefix(TRANSCRIPTS)
        .and_then(|paths| serde_json::from_str::<Vec<String>>(paths).ok());
    !needles.is_empty()
        && needles.iter().all(|needle| !normalize(needle).is_empty())
        && paths.is_some_and(|paths| !paths.is_empty() && paths.iter().all(|path| !path.is_empty()))
}

/// Match human text in Claude and Codex rows without treating embedded tool output as a turn.
fn matches_user(row: &Value, needles: &[String]) -> bool {
    if row["isSidechain"] == true
        || row["isMeta"] == true
        || row["isCompactSummary"] == true
        || row["turnOrigin"]
            .as_str()
            .is_some_and(|kind| kind != "human")
        || row["origin"]["kind"]
            .as_str()
            .is_some_and(|kind| kind != "human")
    {
        return false;
    }
    let matches_text = |value: &Value| {
        value.as_str().is_some_and(|text| {
            let text = normalize(text);
            needles.iter().any(|needle| text.contains(needle))
        })
    };
    match row["type"].as_str() {
        Some("user") => {
            let content = &row["message"]["content"];
            matches_text(content)
                || content.as_array().is_some_and(|blocks| {
                    blocks
                        .iter()
                        .any(|block| block["type"] == "text" && matches_text(&block["text"]))
                })
        }
        Some("event_msg") if row["payload"]["type"] == "user_message" => {
            matches_text(&row["payload"]["message"])
        }
        _ => false,
    }
}

/// Read one JSONL transcript and collect matching line numbers. Any read error invalidates the scan.
fn matched_lines(path: &str, needles: &[String]) -> Result<Vec<usize>, String> {
    let metadata = std::fs::metadata(path).map_err(|error| format!("{path}: {error}"))?;
    if !metadata.is_file() {
        return Err(format!("{path}: expected a regular transcript file"));
    }
    let file = File::open(path).map_err(|error| format!("{path}: {error}"))?;
    let mut matches = Vec::new();
    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line_no = index + 1;
        let line = line.map_err(|error| format!("{path}:{line_no}: {error}"))?;
        if line.trim().is_empty() {
            continue;
        }
        let row: Value = serde_json::from_str(&line)
            .map_err(|error| format!("{path}:{line_no}: invalid JSONL row ({error})"))?;
        if !row.is_object() {
            return Err(format!("{path}:{line_no}: expected a JSON object"));
        }
        if matches_user(&row, needles) {
            matches.push(line_no);
        }
    }
    Ok(matches)
}

/// Search explicit JSONL paths for any of the needles and return grep-style status codes.
pub(crate) fn run(args: &[String]) -> i32 {
    let Some(separator) = args.iter().position(|arg| arg == "--") else {
        eprintln!(
            "usage: plangraph router scan-user NEEDLE [NEEDLE ...] -- TRANSCRIPT [TRANSCRIPT ...]"
        );
        return 2;
    };
    let (original, transcripts) = (&args[..separator], &args[separator + 1..]);
    let needles: Vec<_> = original.iter().map(|needle| normalize(needle)).collect();
    if needles.is_empty() || needles.iter().any(String::is_empty) || transcripts.is_empty() {
        eprintln!("router scan-user: expected nonempty needles and at least one transcript");
        return 2;
    }
    let lines: Result<Vec<_>, _> = transcripts
        .iter()
        .map(|path| matched_lines(path, &needles))
        .collect();
    let lines = match lines {
        Ok(lines) => lines,
        Err(error) => {
            eprintln!("router scan-user: {error}");
            return 2;
        }
    };
    if lines.iter().all(Vec::is_empty) {
        println!(
            "{NEEDLES}{}{TRANSCRIPTS}{}",
            serde_json::json!(original),
            serde_json::json!(transcripts)
        );
        return 1;
    }
    for (path, matches) in transcripts.iter().zip(lines) {
        for line in matches {
            println!("{}:{line}", serde_json::json!(path));
        }
    }
    0
}
