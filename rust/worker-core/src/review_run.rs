//! Read completed reviewer output from a saved spawner run without treating diagnostic text as a verdict.
use crate::review_split::parse_verdict_text;
use crate::review_text::{record_answer, render_review, review_leg};
use serde_json::{json, Value};
use std::fs;
use std::io::{self, Read};
use std::path::Path;

const MAX_REVIEW_LOG_BYTES: u64 = 8 * 1024 * 1024;

/// Identify transport interruptions for an attempt that produced no verdict.
pub fn transport_interrupted(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    [
        "econnreset",
        "econnrefused",
        "etimedout",
        "connection reset by peer",
        "broken pipe",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

/// Allow three retries with increasing delays before moving to a different leg.
pub fn transport_backoff(retries: usize) -> Option<std::time::Duration> {
    [1, 2, 4]
        .get(retries)
        .copied()
        .map(std::time::Duration::from_secs)
}

fn mimo_pro(leg: &Value) -> bool {
    leg["model"]
        .as_str()
        .or_else(|| leg["id"].as_str())
        .is_some_and(|model| model.ends_with("mimo-v2.6-pro"))
}

/// Order fallback candidates by route preference, deferring MiMo Pro until the end.
pub fn fallback_legs(legs: &[Value]) -> impl Iterator<Item = &Value> {
    legs.iter()
        .filter(|leg| !mimo_pro(leg))
        .chain(legs.iter().filter(|leg| mimo_pro(leg)))
}

pub fn read_live_log(path: &Path) -> io::Result<Option<String>> {
    if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return Ok(None);
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let Ok(file) = options.open(path) else {
        return Ok(None);
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_REVIEW_LOG_BYTES {
        return Ok(None);
    }
    let mut text = String::new();
    file.take(MAX_REVIEW_LOG_BYTES + 1)
        .read_to_string(&mut text)?;
    Ok((text.len() as u64 <= MAX_REVIEW_LOG_BYTES).then_some(text))
}

/// A saved tail can diagnose a lost verdict but cannot override a rendered response.
pub fn report(record: &Value, answer: Option<&str>) -> Result<Value, String> {
    let id = record["run_id"].as_str().unwrap_or("unknown run");
    let verdict = answer.and_then(parse_verdict_text);
    if verdict.is_none()
        && record_answer(record)
            .as_deref()
            .and_then(parse_verdict_text)
            .is_some()
    {
        return Err(format!(
            "{id}: saved verdict could not be read from review log"
        ));
    }
    let findings: Vec<String> = answer
        .unwrap_or_default()
        .lines()
        .map(str::trim_start)
        .filter(|line| {
            matches!(
                line.split_whitespace().next(),
                Some("HIGH" | "MED" | "LOW" | "NEW-REQ" | "PROCESS")
            )
        })
        .map(crate::redact::redact)
        .collect();
    let leg = review_leg(record);
    Ok(json!({"run_id":id,"leg":leg["id"],"harness":leg["harness"],
        "verdict":verdict.map(|verdict| verdict.as_str()),"findings":findings}))
}

/// Read the protected final answer of a completed run from its canonical live log.
pub fn inspect(state: &Path, id: &str) -> Result<Value, String> {
    use crate::run::record::{run_dir, RunRecord};
    let directory = run_dir(state, id).map_err(|e| e.to_string())?;
    let record = RunRecord::read(state, id)
        .map_err(|e| format!("{id}: {e}"))?
        .to_value();
    if record["run_id"] != id || record["role"] != "review" || record["status"] != "completed" {
        return Err(format!("{id}: expected a completed review run"));
    }
    let raw = read_live_log(&directory.join("live.log")).ok().flatten();
    let answer = raw.as_deref().and_then(|raw| render_review(&record, raw));
    report(&record, answer.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route() -> [Value; 5] {
        [
            json!({"id":"primary"}),
            json!({"id":"early-mimo","model":"mimo-v2.6-pro"}),
            json!({"id":"second"}),
            json!({"id":"late-mimo","model":"mimo-v2.6-pro"}),
            json!({"id":"third"}),
        ]
    }

    #[test]
    fn fixround_fallback_orders_only_unvisited_legs() {
        let legs = route();
        let ids = |current: usize| {
            fallback_legs(&legs[current + 1..])
                .map(|leg| leg["id"].as_str().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(1), ["second", "third", "late-mimo"]);
        assert_eq!(ids(2), ["third", "late-mimo"]);
        assert_eq!(ids(3), ["third"]);
    }

    #[test]
    fn retries_reach_deferred_legs_after_the_last_non_mimo_leg() {
        let legs = route();
        let ids = |attempted: &[usize]| {
            fallback_legs(&legs)
                .filter(|leg| {
                    !attempted
                        .iter()
                        .any(|&index| legs[index]["id"] == leg["id"])
                })
                .map(|leg| leg["id"].as_str().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&[0]), ["second", "third", "early-mimo", "late-mimo"]);
        assert_eq!(ids(&[0, 2]), ["third", "early-mimo", "late-mimo"]);
        assert_eq!(ids(&[0, 2, 4]), ["early-mimo", "late-mimo"]);
        assert_eq!(ids(&[0, 2, 4, 1]), ["late-mimo"]);
    }
}
