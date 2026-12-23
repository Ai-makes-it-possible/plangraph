//! The ready marker of a session and the handoff and card it names, judged before a recycle.
//! It reads files only.

use super::{Watch, WatchHost};
use crate::session::restart::{
    lifecycle::{sha256_hex, sha256_of},
    successor::Checked,
};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

const CARD_MAX_LINES: usize = 40;

/// A ready marker as read once, with the hash of those bytes.
pub(super) struct Marker {
    pub doc: Value,
    pub sha256: String,
}

impl Marker {
    /// The ready marker of a session.
    pub(super) fn read(guard: &Path, sid: &str) -> Option<Self> {
        let bytes = fs::read(guard.join(format!("{sid}.ready.json"))).ok()?;
        let doc: Value = serde_json::from_slice(&bytes).ok()?;
        doc.is_object().then(|| Self {
            doc,
            sha256: sha256_hex(&bytes),
        })
    }
}

/// The router's card when its ready marker names none: its standing card, the one with the
/// lowest number among `routing-<number>.card.md` in the status directory. Without one it is
/// the directory itself, which the pair check refuses as no card.
pub(super) fn router_card(watch: &Watch<'_>, role: &str) -> PathBuf {
    let status = watch.router.join("status");
    fs::read_dir(&status)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let number = name
                .strip_prefix(role)?
                .strip_prefix('-')?
                .strip_suffix(".card.md")?;
            Some((number.parse::<u64>().ok()?, name))
        })
        .min()
        .map_or_else(|| status.clone(), |(_, name)| status.join(name))
}

/// The pair a fresh marker names, hashed as it was judged, or the reason it is refused.
pub(super) fn check_pair(
    host: &dyn WatchHost,
    marker: &Marker,
    fallback_card: Option<PathBuf>,
    launched: Option<f64>,
) -> Result<Checked, String> {
    let ready = &marker.doc;
    let Some(launched) = launched else {
        return Err("launch time unknown".into());
    };
    let Some(ts) = ready["ts"].as_f64().filter(|t| t.is_finite()) else {
        return Err("ready marker time unknown".into());
    };
    if ts < launched {
        return Err("ready marker older than launch (ignored)".into());
    }
    for key in [
        "handoff",
        "cwd",
        "card",
        "handoff_snapshot",
        "card_snapshot",
    ] {
        if ready.get(key).is_some_and(|v| !v.is_string()) {
            return Err(format!("ready marker {key} must be a string"));
        }
    }
    let text = |key: &str| ready[key].as_str().filter(|s| !s.is_empty());
    let base = PathBuf::from(text("cwd").unwrap_or("/"));
    let absolute = |s: &str| base.join(s);
    let mut handoff = absolute(text("handoff").ok_or("ready marker names no handoff")?);
    let mut card = text("card")
        .map(absolute)
        .or(fallback_card)
        .unwrap_or_else(|| handoff.with_extension("card.md"));
    // A marker with a snapshot pair is judged on the pair as it was at ready, never on a
    // mix of a snapshot and an original.
    if text("handoff_snapshot").is_some() != text("card_snapshot").is_some() {
        return Err("snapshot pair incomplete: rerun ready".into());
    }
    for (key, snapshot) in [("handoff", "handoff_snapshot"), ("card", "card_snapshot")] {
        let Some(path) = text(snapshot) else {
            continue;
        };
        if ready.get(format!("{key}_sha256")).is_none() {
            return Err(format!("{key} snapshot has no {key}_sha256: rerun ready"));
        }
        *(if key == "handoff" {
            &mut handoff
        } else {
            &mut card
        }) = absolute(path);
    }
    let handoff_sha256 = fs::metadata(&handoff)
        .ok()
        .filter(|m| m.is_file())
        .and_then(|_| sha256_of(&handoff));
    let Some(handoff_sha256) = handoff_sha256 else {
        return Err(if text("handoff_snapshot").is_some() {
            "handoff snapshot missing/unreadable".into()
        } else {
            "handoff missing/unreadable".into()
        });
    };
    let Ok(body) = fs::read(&card) else {
        return Err(format!("no card ({})", card.display()));
    };
    let card_sha256 = sha256_hex(&body);
    for (key, found) in [("handoff", &handoff_sha256), ("card", &card_sha256)] {
        let recorded = ready.get(format!("{key}_sha256"));
        if recorded.is_some_and(|want| want.as_str() != Some(found)) {
            return Err("edited after ready: rerun ready".into());
        }
    }
    let lines = String::from_utf8_lossy(&body);
    if lines.lines().all(|line| line.trim().is_empty()) {
        return Err(format!("card empty ({})", card.display()));
    }
    let count = lines.lines().count();
    if count > CARD_MAX_LINES {
        return Err(format!(
            "card has {count} lines > {CARD_MAX_LINES} ({})",
            card.display()
        ));
    }
    if let Some(why) = host.card_problem(&card) {
        return Err(format!("card format: {why} ({})", card.display()));
    }
    Ok(Checked {
        marker_sha256: marker.sha256.clone(),
        handoff,
        handoff_sha256,
        card,
        card_sha256,
    })
}
