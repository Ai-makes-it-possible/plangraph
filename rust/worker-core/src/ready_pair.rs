//! The ready marker of a handoff: the one check of its handoff and card pair, and the
//! late-note sidecar `<handoff stem>.late-notes.md`. The direct successor, the restart, the
//! watchdog's `ready-verify` and `resume-digest` all use it.

use crate::{redact::redact, run::record_io::atomic_write_private_in_existing_dir};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

const MARKER_MAX: u64 = 1 << 16;
/// The largest handoff or card that is read, hashed or compared.
const FILE_MAX: u64 = 1 << 20;
/// The most changed lines written per file.
const LINES_MAX: usize = 200;
/// The largest line-by-line comparison, in cells; a larger change lists every line.
const CELLS_MAX: usize = 4_000_000;
/// The first line of a sidecar names the marker it belongs to.
pub const SIDECAR_KEY: &str = "ready_marker_sha256: ";

/// The context guard's state directory: ready markers and attended leases live here.
pub fn guard_dir(home: &Path) -> PathBuf {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    var("AUTOOS_CTX_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            var("XDG_STATE_HOME")
                .map_or_else(|| home.join(".local/state"), PathBuf::from)
                .join("autoos/ctx-guard")
        })
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The bytes of a regular file of at most `max` bytes.
fn read_bounded(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(max + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(io::Error::other("too large"));
    }
    Ok(bytes)
}

/// A ready marker and the hash of exactly the bytes it was parsed from.
pub struct Marker {
    pub doc: Value,
    pub sha256: String,
}

impl Marker {
    pub fn read(path: &Path) -> io::Result<Self> {
        let bytes = read_bounded(path, MARKER_MAX)?;
        let doc: Value = serde_json::from_slice(&bytes)?;
        if !doc.is_object() {
            return Err(io::Error::other("not a JSON object"));
        }
        Ok(Self {
            doc,
            sha256: hex(&bytes),
        })
    }

    /// The marker in `dir` whose bytes hash to `sha256`.
    pub fn find(dir: &Path, sha256: &str) -> Option<Self> {
        fs::read_dir(dir)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().ends_with(".ready.json"))
            })
            .filter_map(|path| Self::read(&path).ok())
            .find(|marker| marker.sha256 == sha256)
    }
}

/// Whether the marker binds a restart to a checked pair: it names a snapshot, or it is a
/// version 2 marker. Older markers leave a manual restart as it was.
pub fn commits_to_pair(marker: &Value) -> bool {
    marker["v"] == 2
        || ["handoff_snapshot", "card_snapshot"]
            .iter()
            .any(|key| !marker[*key].is_null())
}

/// The verified files a restart starts from.
#[derive(Debug)]
pub struct Pair {
    pub handoff: PathBuf,
    pub card: Option<PathBuf>,
    pub original_handoff: PathBuf,
    pub original_card: Option<PathBuf>,
    /// The pair is the snapshot taken at `ready`, not the originals.
    pub snapshot: bool,
}

/// The path a marker names under `key`, resolved against its working directory.
pub fn named(marker: &Value, key: &str) -> Option<PathBuf> {
    let value = marker[key].as_str().filter(|value| !value.is_empty())?;
    let base = marker["cwd"].as_str().filter(|cwd| !cwd.is_empty());
    Some(Path::new(base.unwrap_or("/")).join(value))
}

fn same_file(one: &Path, other: &Path) -> bool {
    one == other
        || fs::canonicalize(one)
            .ok()
            .zip(fs::canonicalize(other).ok())
            .is_some_and(|(a, b)| a == b)
}

/// `<stem>.ready-snapshot.md` next to `original`: where `ready` puts its copy.
fn snapshot_of(original: &Path) -> PathBuf {
    let stem = original.file_stem().unwrap_or_default().to_string_lossy();
    original.with_file_name(format!("{stem}.ready-snapshot.md"))
}

fn check_hash(marker: &Value, key: &str, path: &Path) -> Result<(), String> {
    let want = marker[key]
        .as_str()
        .ok_or_else(|| format!("the marker has no {key}"))?;
    let bytes = read_bounded(path, FILE_MAX)
        .map_err(|error| format!("{} unreadable: {error}", path.display()))?;
    if hex(&bytes) != want {
        return Err(format!("{} does not match {key}", path.display()));
    }
    Ok(())
}

/// The pair a marker vouches for. A marker that names a snapshot commits to both snapshots;
/// a version 2 marker without them to both originals. Err says what is wrong: nothing may
/// then be started from either file.
pub fn verify(marker: &Value) -> Result<Pair, String> {
    let original_handoff = named(marker, "handoff").ok_or("the marker names no handoff")?;
    let original_card = named(marker, "card");
    let snapshot = ["handoff_snapshot", "card_snapshot"]
        .iter()
        .any(|key| !marker[*key].is_null());
    if snapshot {
        let card = original_card
            .clone()
            .ok_or("partial snapshot pair: the marker names no card")?;
        let mut pair = Vec::new();
        for (key, hash, original) in [
            ("handoff_snapshot", "handoff_sha256", &original_handoff),
            ("card_snapshot", "card_sha256", &card),
        ] {
            let path = named(marker, key)
                .ok_or_else(|| format!("partial snapshot pair: the marker names no {key}"))?;
            if !same_file(&path, &snapshot_of(original)) {
                return Err(format!(
                    "{key} {} is not the snapshot of {}",
                    path.display(),
                    original.display()
                ));
            }
            check_hash(marker, hash, &path)?;
            pair.push(path);
        }
        let card = pair.pop();
        return Ok(Pair {
            handoff: pair.pop().unwrap_or_default(),
            card,
            original_handoff,
            original_card,
            snapshot: true,
        });
    }
    let whole = marker["v"] == 2;
    for (path, key) in [
        (Some(&original_handoff), "handoff_sha256"),
        (original_card.as_ref(), "card_sha256"),
    ] {
        match path {
            Some(path) if whole || !marker[key].is_null() => check_hash(marker, key, path)?,
            Some(_) => {}
            None if whole => return Err("the marker names no card".into()),
            None => {}
        }
    }
    if !original_handoff.is_file() {
        return Err(format!("{} unreadable", original_handoff.display()));
    }
    Ok(Pair {
        handoff: original_handoff.clone(),
        card: original_card.clone(),
        original_handoff,
        original_card,
        snapshot: false,
    })
}

/// The sidecar next to the original handoff.
pub fn sidecar_of(original: &Path) -> PathBuf {
    let stem = original.file_stem().unwrap_or_default().to_string_lossy();
    original.with_file_name(format!("{stem}.late-notes.md"))
}

/// The text of a file with secrets withheld before any line of it is compared or kept.
fn read_redacted(path: &Path) -> io::Result<String> {
    let bytes = read_bounded(path, FILE_MAX)?;
    Ok(redact(
        &String::from_utf8_lossy(&bytes).replace("\r\n", "\n"),
    ))
}

/// Write, refresh or remove the sidecar of a snapshot pair: what changed in the originals
/// after `ready`. Returns the sidecar that now exists.
pub fn write_late_notes(marker: &Marker, pair: &Pair) -> io::Result<Option<PathBuf>> {
    if !pair.snapshot {
        return Ok(None);
    }
    let sidecar = sidecar_of(&pair.original_handoff);
    let mut sections = String::new();
    for (label, now, then) in [
        ("handoff", Some(&pair.original_handoff), Some(&pair.handoff)),
        ("card", pair.original_card.as_ref(), pair.card.as_ref()),
    ] {
        let (Some(now), Some(then)) = (now, then) else {
            continue;
        };
        let before = read_redacted(then)?;
        let changed = match read_redacted(now) {
            Ok(after) => changes(&before, &after),
            Err(error) => vec![format!("! it can no longer be read: {error}")],
        };
        if changed.is_empty() {
            continue;
        }
        sections.push_str(&format!(
            "\n## {label} changed after ready ({})\n",
            now.display()
        ));
        for line in changed.iter().take(LINES_MAX) {
            sections.push_str(line);
            sections.push('\n');
        }
        if changed.len() > LINES_MAX {
            sections.push_str(&format!(
                "! {} more changed lines (see the file)\n",
                changed.len() - LINES_MAX
            ));
        }
    }
    if sections.is_empty() {
        return match fs::remove_file(&sidecar) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(None),
        };
    }
    let text = format!(
        "{SIDECAR_KEY}{}\n\n# Late notes: edited after ready; the restart started from {}\n{sections}",
        marker.sha256,
        pair.handoff.display(),
    );
    atomic_write_private_in_existing_dir(&sidecar, text.as_bytes())?;
    Ok(Some(sidecar))
}

/// The lines that are new (`+ `), then the lines that are gone (`- `), by the longest
/// common run of lines.
fn changes(before: &str, after: &str) -> Vec<String> {
    let mut old: Vec<&str> = before.lines().collect();
    let mut new: Vec<&str> = after.lines().collect();
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    old.drain(..head);
    new.drain(..head);
    let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    old.truncate(old.len() - tail);
    new.truncate(new.len() - tail);
    let (rows, columns) = (old.len() + 1, new.len() + 1);
    let mut kept_old = vec![false; old.len()];
    let mut kept_new = vec![false; new.len()];
    if rows.saturating_mul(columns) <= CELLS_MAX {
        // common[i][j]: the common lines of old[i..] and new[j..].
        let mut common = vec![0u32; rows * columns];
        for i in (0..old.len()).rev() {
            for j in (0..new.len()).rev() {
                common[i * columns + j] = if old[i] == new[j] {
                    common[(i + 1) * columns + j + 1] + 1
                } else {
                    common[(i + 1) * columns + j].max(common[i * columns + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < old.len() && j < new.len() {
            if old[i] == new[j] {
                (kept_old[i], kept_new[j]) = (true, true);
                (i, j) = (i + 1, j + 1);
            } else if common[(i + 1) * columns + j] >= common[i * columns + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    let gone = |lines: &[&str], kept: &[bool], mark: &str| -> Vec<String> {
        lines
            .iter()
            .zip(kept)
            .filter(|(_, kept)| !**kept)
            .map(|(line, _)| format!("{mark} {line}"))
            .collect()
    };
    let mut out = gone(&new, &kept_new, "+");
    out.extend(gone(&old, &kept_old, "-"));
    out
}
