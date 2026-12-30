use super::{
    handoff_paths,
    lifecycle::sha256_of,
    ready::{Binding, Guard, BINDING_PREFIX, FROZEN_PREFIX, PROOF_PREFIX},
};
use crate::session::{
    paths::{read_text, resolve, var, Paths},
    policy, role_of, Request,
};
use chrono::NaiveDateTime;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

pub(super) struct Card {
    pub path: PathBuf,
    pub handoff: PathBuf,
    pub ready: Option<Guard>,
}

// The private card locator is recognised only by a deferred lifecycle launch.
pub(super) const READY_CARD: &str = "ready-pair:";

/// Leave the bound child time to resolve a late acknowledgement as well as start.
pub(super) fn launch_timeout(args: &[String]) -> Duration {
    let ready = args
        .windows(2)
        .any(|args| args[0] == "--card" && args[1].starts_with(READY_CARD));
    let identity = if ready {
        crate::session::identity::resolve_budget(true)
    } else {
        0.0
    };
    Duration::from_secs_f64(120.0 + identity)
}

/// Accept the explicitly bound pair and require the target to still be local.
fn bound(request: &Request, locator: &str) -> Result<Card, String> {
    let local = var("FLEET_LOCAL_HOST").unwrap_or_else(crate::session::local_hostname);
    let args = &request.args;
    if !super::lifecycle::spec_host_is_local(&request.spec, &local)
        || args
            .option("host")
            .is_some_and(|name| !crate::session::placement::name_is_local(&local, name))
    {
        return Err("ready launch target is no longer local".into());
    }
    let locator = Path::new(locator);
    let handoff = args.option("handoff").map(Path::new);
    let invalid = "invalid ready pair binding";
    if handoff.and_then(Path::parent) != locator.parent()
        || !locator
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(BINDING_PREFIX))
    {
        return Err(invalid.into());
    }
    let binding: Binding = crate::record_file::read_json(locator)
        .ok()
        .and_then(|value| serde_json::from_value(value).ok())
        .ok_or(invalid)?;
    let pair = binding.pair;
    if handoff != Some(pair.handoff.as_path())
        || binding
            .guard
            .prompt_source
            .as_ref()
            .is_some_and(|source| source != &pair.handoff && source != &pair.card)
    {
        return Err("ready pair changed".into());
    }
    let receipt = binding.guard.receipt.as_deref().filter(|path| {
        path.parent() == pair.handoff.parent()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(PROOF_PREFIX))
    });
    if receipt.is_none() {
        return Err("invalid ready admission path".into());
    }
    pair.bytes(&args.role)?;
    Ok(Card {
        path: pair.card,
        handoff: pair.handoff,
        ready: Some(binding.guard),
    })
}

pub(in crate::session) fn ready_locator(request: &Request) -> Option<&str> {
    request
        .args
        .option("card")
        .and_then(|card| card.strip_prefix(READY_CARD))
        .filter(|_| var("FLEET_DEFER_RECORD").as_deref() == Some("1"))
}

pub(super) fn newest(request: &Request, paths: &Paths) -> Result<Option<Card>, String> {
    let args = &request.args;
    if let Some(locator) = ready_locator(request) {
        return bound(request, locator).map(Some);
    }
    let cwd = Path::new(&args.cwd);
    let absolute = |s: &str| absolute(cwd, &paths.home, s);
    let ready = ready_marker(&request.spec, paths);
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
            let date = NaiveDateTime::parse_from_str(stamp, "%Y-%m-%dT%H:%MZ").ok();
            Some((date, info.modified().ok(), path, handoff, text))
        })
        .max_by(|a, b| (&a.0, &a.1, &a.2).cmp(&(&b.0, &b.1, &b.2)));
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
    if let Some(handoff) = saved_ready_handoff(request, paths, &path) {
        if !handoff.is_file() {
            return Err(format!(
                "saved ready card {} has no readable handoff",
                path.display()
            ));
        }
        return Ok(Some(Card {
            path,
            handoff,
            ready: None,
        }));
    }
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
    // A ready marker with a snapshot pair names the pair as it was at ready: a later edit of
    // the original handoff or card must not change what the restart starts from. The pair
    // counts only while its bytes still match the hashes recorded at ready.
    let marked = |key: &str| ready[key].as_str().filter(|s| !s.is_empty()).map(absolute);
    if let (Some(card), Some(handoff_snapshot)) =
        (marked("card_snapshot"), marked("handoff_snapshot"))
    {
        let matches = |file: &Path, key: &str| {
            ready[key]
                .as_str()
                .is_some_and(|want| sha256_of(file).as_deref() == Some(want))
        };
        let selected = marked("card").as_ref() == Some(&path) || card == path;
        if selected && matches(&handoff_snapshot, "handoff_sha256") && matches(&card, "card_sha256")
        {
            return Ok(Some(Card {
                path: card,
                handoff: handoff_snapshot,
                ready: None,
            }));
        }
    }
    Ok(Some(Card {
        path,
        handoff,
        ready: None,
    }))
}

/// Recognize the selected card and handoff published together in a private ready directory.
fn saved_ready_handoff(request: &Request, paths: &Paths, selected: &Path) -> Option<PathBuf> {
    let saved = |field| {
        request.spec[field]
            .as_str()
            .map(|value| absolute(Path::new(&request.args.cwd), &paths.home, value))
    };
    let card = saved("card")?;
    let handoff = saved("handoff")?;
    let dir = card.parent()?;
    (selected == card
        && card == handoff.with_extension("card.md")
        && dir.parent() == Some(resolve(&paths.state.join("launch")).as_path())
        && dir.file_name()?.to_str()?.starts_with(FROZEN_PREFIX))
    .then_some(handoff)
}

fn card_header(card: &str) -> Option<(&str, &str)> {
    let (_, fields) = card.lines().next()?.split_once(" card · ")?;
    let (session, stamp) = fields.split_once('·').unwrap_or((fields, ""));
    Some((session.trim(), stamp.trim()))
}

/// Check a card's role using its header or the existing filename fallback.
pub(super) fn matches_role(role: &str, path: &Path, text: &str) -> bool {
    let text = crate::session::paths::normalize(text);
    let (session, _) = card_header(&text).unwrap_or_default();
    belongs(role, path, session)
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

fn ready_marker(spec: &Value, paths: &Paths) -> Value {
    let Some(session) = spec["session_id"]
        .as_str()
        .filter(|s| s.len() == 36 && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
    else {
        return Value::Null;
    };
    policy::load(&guard_dir(&paths.home).join(format!("{session}.ready.json"))).unwrap_or_default()
}

/// The context guard's state directory: ready markers and attended leases live here.
pub(super) fn guard_dir(home: &Path) -> PathBuf {
    var("AUTOOS_CTX_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(|| attendance_dir(home))
}

/// Read leases where the attendance hook publishes them.
pub(super) fn attendance_dir(home: &Path) -> PathBuf {
    var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/state"))
        .join("autoos/ctx-guard")
}
