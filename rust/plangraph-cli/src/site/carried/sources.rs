//! Resolve the predecessor and the card cutoff as one input to the carried digest.

use super::super::predecessor::{card_stamp, handoff_of, original_of, Places};
use super::super::resume::role_of;
use chrono::{DateTime, Utc};
use pg_worker_core::run::record_file::open_record;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

/// Use the earlier timestamp, or no cutoff when a ready snapshot has only the epoch marker.
fn card_time(mut file: fs::File) -> Option<DateTime<Utc>> {
    let written = file.metadata().ok()?.modified().ok()?;
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    let stamp = card_stamp(&text)?.and_utc();
    (written != std::time::UNIX_EPOCH).then(|| stamp.min(written.into()))
}

pub(super) fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}
/// The launch records of the role's numbered sessions, by counter.
fn sessions(routing: &Path, role: &str) -> BTreeMap<u64, Value> {
    let launch = routing.join("launch");
    let numbered = fs::read_dir(launch.join("sessions"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"));
    let mut found = BTreeMap::new();
    for path in [
        launch.join(format!("{role}.json")),
        launch.join(format!("{role}.pending.json")),
    ]
    .into_iter()
    .chain(numbered)
    {
        let Some(record) = read_json(&path) else {
            continue;
        };
        let counter = record["session_name"]
            .as_str()
            .filter(|name| role_of(name, &BTreeMap::new()) == role)
            .and_then(|name| name.rsplit_once('-')?.1.parse().ok());
        if let Some(counter) = counter {
            found.insert(counter, record);
        }
    }
    found
}

/// The launch command provides this pair even when its successor has yet to be recorded.
fn spawn_pair(role: &str) -> Option<(String, PathBuf)> {
    let (bound_role, id, card): (String, String, PathBuf) =
        serde_json::from_str(&std::env::var("PLANGRAPH_READY_DIGEST").ok()?).ok()?;
    let valid_id = id
        .split('-')
        .map(|part| {
            part.bytes()
                .all(|byte| byte.is_ascii_hexdigit())
                .then_some(part.len())
        })
        .eq([Some(8), Some(4), Some(4), Some(4), Some(12)]);
    (bound_role == role && valid_id && card.is_absolute()).then_some((id, card))
}

fn record_card(places: &Places, record: &Value) -> Option<PathBuf> {
    let resolve = |path: &str| {
        if let Some(rest) = path.strip_prefix("~/") {
            places.home.join(rest)
        } else {
            Path::new(record["cwd"].as_str().unwrap_or(".")).join(path)
        }
    };
    if let Some(card) = record.get("predecessor_card") {
        return card.as_str().filter(|path| !path.is_empty()).map(resolve);
    }
    if let Some(card) = record["card"].as_str().filter(|path| !path.is_empty()) {
        return Some(resolve(card));
    }
    let handoff = resolve(record["handoff"].as_str().filter(|path| !path.is_empty())?);
    Some(original_of(&handoff).with_extension("card.md"))
}

/// Use the exact ready pair, or the older counters and role card for an ordinary launch.
pub(super) fn predecessors(
    places: &Places,
    role: &str,
    job: Option<&Path>,
) -> (Vec<Value>, bool, Option<DateTime<Utc>>) {
    let mut records: Vec<_> = sessions(&places.routing, role)
        .into_values()
        .rev()
        .collect();
    let find = |key: &str, id: &str| records.iter().position(|record| record[key] == id);
    let own = places
        .session_id
        .as_deref()
        .and_then(|id| find("session_id", id))
        .or_else(|| find("job_id", job?.file_name()?.to_str()?));
    let pair = spawn_pair(role)
        .map(|(id, card)| (id, Some(card)))
        .or_else(|| {
            let record = &records[own?];
            let id = record["predecessor_session_id"]
                .as_str()
                .filter(|id| !id.is_empty())?;
            // An unavailable card leaves the digest without a cutoff for this predecessor.
            Some((id.to_owned(), record_card(places, record)))
        });
    let (first, card) = if let Some((id, path)) = pair {
        let card = path
            .as_deref()
            .and_then(|path| open_record(path).ok())
            .and_then(card_time);
        let Some(first) = find("session_id", &id) else {
            return (
                vec![json!({"session_id": id, "session_name": id})],
                own.is_some(),
                card,
            );
        };
        (first, card)
    } else {
        let card = handoff_of(&places.routing, &places.home, role).and_then(|handoff| {
            let path = original_of(&handoff).with_extension("card.md");
            if !fs::metadata(&path).ok()?.is_file() {
                return None;
            }
            card_time(fs::File::open(path).ok()?)
        });
        (own.map_or(0, |own| own + 1), card)
    };
    drop(records.drain(..first));
    (records, own.is_some(), card)
}
