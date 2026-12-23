//! The one read of stored review verdicts: the review results the supervisor sealed in the state
//! directory and, for the change-over, a named folder of review files.
use crate::land::SingleSeats;
use pg_worker_core::{
    review_split::{digest, key_tail, normalize_head_tail, required_review_leg, unquoted_lines},
    run::record::{normalize_item_key, valid_run_id, RunRecord},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{ErrorKind, Read},
    path::Path,
};

const FILE_CAP: u64 = 8 << 20;

/// One stored answer of a reviewer about one head.
#[derive(Clone, Debug)]
pub(crate) struct Verdict {
    pub source: String,
    /// Item keys the review was admitted for; `None` for a review of the whole pull request.
    pub keys: Option<BTreeSet<String>>,
    /// Start of the reviewed range; `None` for a review of the whole pull request.
    pub base: Option<String>,
    pub head: String,
    pub reviewers: Vec<String>,
    pub accepted: bool,
    /// The run completed on a leg that the review route admits.
    pub admitted: bool,
}

/// Everything readable, plus what names a head (empty: any head) and could not be read.
#[derive(Clone, Debug, Default)]
pub(crate) struct Stored {
    pub verdicts: Vec<Verdict>,
    pub unread: Vec<(String, String)>,
}

/// Read the sealed review results under `state` and the review files in `folder`.
pub(crate) fn read(state: Option<&Path>, folder: Option<&Path>) -> Stored {
    let mut stored = Stored::default();
    if let Some(state) = state {
        sealed(state, &mut stored);
    }
    if let Some(folder) = folder {
        files(folder, &mut stored);
    }
    stored
}

/// Read a regular file within the size limit.
fn bounded(path: &Path) -> Result<Vec<u8>, String> {
    if !fs::symlink_metadata(path)
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("not a regular file".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(FILE_CAP + 1).read_to_end(&mut bytes))
        .map_err(|error| error.to_string())?;
    (bytes.len() as u64 <= FILE_CAP)
        .then_some(bytes)
        .ok_or_else(|| "file is too large".into())
}

type Parts = BTreeMap<(String, String, String), (u64, BTreeMap<u64, Verdict>)>;

/// Collect the supervisor's sealed results; a split review counts when every part was accepted.
fn sealed(state: &Path, stored: &mut Stored) {
    let entries = match fs::read_dir(state.join("runs")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            let reason = format!("stored review runs cannot be listed: {error}");
            return stored.unread.push((String::new(), reason));
        }
    };
    let seats = SingleSeats::configured();
    if let Err(error) = &seats {
        stored.unread.push((String::new(), error.clone()));
    }
    let mut parts = Parts::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(run) = name.to_str().filter(|name| valid_run_id(name)) else {
            continue;
        };
        let Ok(record) = RunRecord::read(state, run) else {
            continue;
        };
        let record = record.to_value();
        if record["checked_review_result"].is_null() {
            continue;
        }
        let Some(head) = record["head_sha"].as_str() else {
            continue;
        };
        match artifact(&entry.path(), run, &record) {
            Ok(result) => {
                let leg = record["chosen_leg"]["id"].as_str().unwrap_or("");
                let admitted = record["role"] == "review"
                    && record["status"] == "completed"
                    && record["served_model_mismatch"] != true
                    && (required_review_leg(leg).is_some()
                        || seats
                            .as_ref()
                            .is_ok_and(|seats| seats.admitting(leg, run, head).is_some()));
                add(run, head, &result, admitted, stored, &mut parts);
            }
            Err(reason) => stored
                .unread
                .push((head.to_owned(), format!("{run}: {reason}"))),
        }
    }
    for ((_, base, head), (total, found)) in parts {
        if found.len() as u64 != total {
            continue;
        }
        let mut joined = Verdict {
            source: String::new(),
            keys: None,
            base: Some(base),
            head,
            reviewers: Vec::new(),
            accepted: true,
            admitted: true,
        };
        let mut sources = Vec::new();
        for part in found.into_values() {
            joined.keys = Some(match (joined.keys.take(), part.keys) {
                (Some(left), Some(right)) => left.intersection(&right).cloned().collect(),
                (left, right) => left.or(right).unwrap_or_default(),
            });
            joined.reviewers.extend(part.reviewers);
            sources.push(part.source);
        }
        joined.source = sources.join("+");
        stored.verdicts.push(joined);
    }
}

/// Load the sealed result and check it against the digest the run record holds.
fn artifact(dir: &Path, run: &str, record: &Value) -> Result<Value, String> {
    let reference = &record["checked_review_result"];
    let attempt = reference["attempt"]
        .as_u64()
        .ok_or("review reference names no attempt")?;
    let bytes = bounded(&dir.join(format!("checked-review-{attempt}.json")))?;
    if reference["artifact_digest"].as_str() != Some(digest(&bytes).as_str()) {
        return Err("sealed review does not match its digest".into());
    }
    let result: Value = serde_json::from_slice(&bytes).map_err(|_| "sealed review is not JSON")?;
    (result["run_id"] == run && result["head"] == record["head_sha"])
        .then_some(result)
        .ok_or_else(|| "sealed review belongs to another run or head".into())
}

/// Record one sealed result, holding accepted split parts until all of them are seen.
fn add(
    run: &str,
    head: &str,
    result: &Value,
    admitted: bool,
    stored: &mut Stored,
    parts: &mut Parts,
) {
    let keys = result["item_keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(normalize_item_key)
        .collect();
    let verdict = Verdict {
        source: run.to_owned(),
        keys: Some(keys),
        base: Some(result["base"].as_str().unwrap_or("").to_owned()),
        head: head.to_owned(),
        reviewers: vec![result["witness"]["family"]
            .as_str()
            .unwrap_or("")
            .to_owned()],
        accepted: result["verdict"] == "PASS",
        admitted,
    };
    let part = &result["part"];
    if part.is_null() || !verdict.accepted {
        return stored.verdicts.push(verdict);
    }
    let (Some(manifest), Some(index), Some(total), true) = (
        part["manifest_digest"].as_str(),
        part["index"].as_u64(),
        part["total"].as_u64(),
        admitted,
    ) else {
        return;
    };
    let group = (
        manifest.to_owned(),
        verdict.base.clone().unwrap_or_default(),
        head.to_owned(),
    );
    let entry = parts.entry(group).or_insert((total, BTreeMap::new()));
    if (1..=entry.0).contains(&index) {
        entry.1.insert(index, verdict);
    }
}

/// Read every answer file of the folder; files with `question` in their name hold no verdict.
fn files(folder: &Path, stored: &mut Stored) {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            let reason = format!("review folder cannot be read: {error}");
            return stored.unread.push((String::new(), reason));
        }
    };
    for entry in entries {
        let Ok(entry) = entry else {
            let reason = "review folder cannot be listed".to_owned();
            return stored.unread.push((String::new(), reason));
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.to_ascii_lowercase().contains("question") {
            continue;
        }
        match bounded(&entry.path())
            .and_then(|bytes| String::from_utf8(bytes).map_err(|_| "file is not UTF-8 text".into()))
        {
            Ok(text) => answer(&name, &text, stored),
            Err(reason) => stored
                .unread
                .push((String::new(), format!("{name}: {reason}"))),
        }
    }
}

/// One answer: a `HEAD:` line, a reviewer and a last line `PASS|CHANGES HIGH=n MED=n LOW=n`.
fn answer(name: &str, text: &str, stored: &mut Stored) {
    let Some(last) = text.lines().rev().map(str::trim).find(|l| !l.is_empty()) else {
        return;
    };
    let last = last.strip_prefix("VERDICT:").unwrap_or(last).trim_start();
    let word = last.split(|c: char| !c.is_ascii_alphabetic()).next();
    let Some(word @ ("PASS" | "CHANGES")) = word else {
        return;
    };
    let heads: BTreeSet<&str> = unquoted_lines(text)
        .filter_map(|line| key_tail(line, "HEAD"))
        .map(normalize_head_tail)
        .collect();
    let mut heads = heads.into_iter();
    let (Some(head), None) = (heads.next(), heads.next()) else {
        return;
    };
    let (Some(high), Some(medium)) = (count(last, "HIGH"), count(last, "MED")) else {
        let reason = format!("{name}: the last line has no HIGH=n and MED=n counts");
        return stored.unread.push((head.to_owned(), reason));
    };
    let reviewer = unquoted_lines(text).find_map(|line| {
        key_tail(line, "REVIEWER").or_else(|| {
            line.trim()
                .strip_prefix("[served by ")?
                .split_whitespace()
                .next()
        })
    });
    stored.verdicts.push(Verdict {
        source: name.to_owned(),
        keys: None,
        base: None,
        head: head.to_owned(),
        reviewers: vec![reviewer.unwrap_or("").trim().to_owned()],
        accepted: word == "PASS" && high == 0 && medium == 0,
        admitted: reviewer.is_some(),
    });
}

/// The number written as `LABEL=n` or `LABEL: n`.
fn count(line: &str, label: &str) -> Option<u64> {
    let rest = line.split_once(label)?.1;
    let rest = rest.trim_start_matches(['=', ':', ' ']);
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}
