use super::handoff_paths;
use crate::session::{
    arguments::Arguments,
    paths::{read_text, resolve, Paths},
    role_of, Request,
};
use chrono::NaiveDateTime;
pub(super) use pg_worker_core::ready_pair::guard_dir;
use pg_worker_core::ready_pair::{commits_to_pair, named, verify, write_late_notes, Marker};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub(super) struct Card {
    pub path: PathBuf,
    pub handoff: PathBuf,
}

pub(super) fn newest(request: &Request, paths: &Paths) -> Result<Option<Card>, String> {
    let args = &request.args;
    let cwd = Path::new(&args.cwd);
    let absolute = |s: &str| absolute(cwd, &paths.home, s);
    // The successor step names the marker it checked: its pair alone, or nothing.
    if let Some(sha) = args.option("ready-marker") {
        let marker = Marker::find(&guard_dir(&paths.home), sha).ok_or_else(|| {
            format!(
                "ready pair of {} refused: no ready marker has the hash {sha}",
                args.role
            )
        })?;
        return pair_card(&marker, args).map(Some);
    }
    let marker = ready_marker(&request.spec, paths);
    let ready = marker
        .as_ref()
        .map(|marker| marker.doc.clone())
        .unwrap_or_default();
    let mut candidates = BTreeMap::new();
    let mut directories = BTreeSet::from([cwd.join("status")]);
    let mut referenced_card = None;
    if let Some(router) = paths.ops.parent() {
        directories.insert(router.join("status"));
    }

    // A ready marker names the watchdog's checked pair. The launch record and
    // explicit card can also point outside the role's status directory.
    for (card, handoff) in [
        (
            request.spec["card"].as_str(),
            request.spec["handoff"].as_str(),
        ),
        (args.option("card"), args.option("handoff")),
        (ready["card"].as_str(), ready["handoff"].as_str()),
    ] {
        let handoff = handoff.filter(|s| !s.is_empty()).map(absolute);
        let card = card.filter(|s| !s.is_empty()).map(absolute);
        if let Some(path) = &card {
            referenced_card = Some(path.clone());
        }
        let card = card.or_else(|| handoff.as_ref().map(|h| h.with_extension("card.md")));
        if let Some(card) = card {
            if let Some(parent) = card.parent() {
                directories.insert(parent.to_owned());
            }
            if handoff.is_some() {
                candidates.insert(card, handoff);
            } else {
                candidates.entry(card).or_insert(None);
            }
        }
    }
    for entry in directories
        .iter()
        .filter_map(|dir| fs::read_dir(dir).ok())
        .flatten()
        .flatten()
    {
        let path = entry.path();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".card.md"))
        {
            candidates.entry(resolve(&path)).or_insert(None);
        }
    }
    let selected = candidates
        .into_iter()
        .filter_map(|(path, handoff)| {
            let info = fs::metadata(&path).ok()?;
            if !info.is_file() {
                return None;
            }
            let text = read_text(&path).ok()?;
            let header = card_header(&text);
            let (session, stamp) = header.unwrap_or_default();
            if !belongs(&args.role, &path, session) {
                return None;
            }
            let date = stamp_of(stamp);
            Some((date, info.modified().ok(), path, handoff, text))
        })
        .max_by(|a, b| (&a.0, &a.1, &a.2).cmp(&(&b.0, &b.1, &b.2)));
    // A marker that commits to a pair decides for its own card: the restart starts from the
    // pair as it was at ready, or not at all.
    if let Some(marker) = marker.as_ref().filter(|m| commits_to_pair(&m.doc)) {
        let current = selected
            .as_ref()
            .map(|(date, _, path, ..)| (*date, path.as_path()));
        if decides(&marker.doc, current) {
            return pair_card(marker, args).map(Some);
        }
    }
    let Some((_, _, path, associated, text)) = selected else {
        return match referenced_card {
            Some(path) => Err(format!(
                "no readable card for {} (referenced {})",
                args.role,
                path.display()
            )),
            None => Ok(None),
        };
    };
    let sibling = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(".card.md"))
        .map(|name| path.with_file_name(format!("{name}.md")));
    let drilldown = text
        .lines()
        .skip_while(|line| line.trim() != "## Drill-down")
        .skip(1)
        .take_while(|line| !line.starts_with("## "));
    let declared = drilldown.flat_map(handoff_paths).next();
    let handoff = declared
        .map(absolute)
        .or_else(|| sibling.filter(|p| p.is_file()))
        .or_else(|| associated.filter(|p| p.is_file()))
        .filter(|p| p.is_file())
        .ok_or_else(|| format!("card {} has no readable handoff", path.display()))?;
    Ok(Some(Card { path, handoff }))
}

/// The restart from the verified pair of `marker`, with what changed since noted beside it.
fn pair_card(marker: &Marker, args: &Arguments) -> Result<Card, String> {
    let pair =
        verify(&marker.doc).map_err(|why| format!("ready pair of {} refused: {why}", args.role))?;
    if !args.dry {
        if let Err(error) = write_late_notes(marker, &pair) {
            eprintln!("fleet-launch: warning: late notes not written: {error}");
        }
    }
    Ok(Card {
        path: resolve(pair.card.as_deref().unwrap_or(&pair.handoff)),
        handoff: resolve(&pair.handoff),
    })
}

fn card_header(card: &str) -> Option<(&str, &str)> {
    let (_, fields) = card.lines().next()?.split_once(" card · ")?;
    let (session, stamp) = fields.split_once('·').unwrap_or((fields, ""));
    Some((session.trim(), stamp.trim()))
}

fn belongs(role: &str, path: &Path, session: &str) -> bool {
    if !session.is_empty() {
        return role_of(session) == role;
    }
    path.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_suffix(".card.md"))
        .is_some_and(|n| {
            n == role
                || n.strip_prefix(role)
                    .and_then(|s| s.strip_prefix('-'))
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        })
}

pub(super) fn absolute(cwd: &Path, home: &Path, path: &str) -> PathBuf {
    let path = path
        .strip_prefix("~/")
        .map_or_else(|| cwd.join(path), |rest| home.join(rest));
    resolve(&path)
}

/// Whether the marker speaks for the restart although `current` is the newest card found: it
/// is about that card, or its own card is gone and none that is left is newer.
fn decides(marker: &Value, current: Option<(Option<NaiveDateTime>, &Path)>) -> bool {
    let Some((date, path)) = current else {
        return true;
    };
    let card = named(marker, "card").map(|card| resolve(&card));
    let snapshot = named(marker, "card_snapshot").map(|card| resolve(&card));
    if [&card, &snapshot]
        .into_iter()
        .any(|p| p.as_deref() == Some(path))
    {
        return true;
    }
    if card.is_some_and(|card| card.is_file()) {
        return false;
    }
    let taken = snapshot
        .and_then(|card| read_text(&card).ok())
        .and_then(|text| stamp_of(card_header(&text)?.1));
    taken.is_none_or(|taken| date.is_none_or(|date| date <= taken))
}

fn stamp_of(stamp: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(stamp, "%Y-%m-%dT%H:%MZ").ok()
}

fn ready_marker(spec: &Value, paths: &Paths) -> Option<Marker> {
    let session = spec["session_id"]
        .as_str()
        .filter(|s| s.len() == 36 && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))?;
    Marker::read(&guard_dir(&paths.home).join(format!("{session}.ready.json"))).ok()
}
