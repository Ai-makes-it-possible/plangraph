//! The late-note sidecar `<handoff stem>.late-notes.md`. A restart from a ready snapshot
//! records there what changed in the original handoff and card after `ready`, so the
//! successor's `resume-digest` shows it.

use super::lifecycle::sha256_of;
use crate::session::paths::resolve;
use pg_worker_core::run::record_io::atomic_write_private_in_existing_dir;
use serde_json::Value;
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

/// How much of one file is compared.
const READ_MAX: u64 = 1 << 20;
/// The most changed lines written per file.
const LINES_MAX: usize = 200;
/// The largest line-by-line comparison, in cells; a larger change lists every line.
const CELLS_MAX: usize = 4_000_000;

/// Write, refresh or remove the sidecar for a restart that starts from `started`. Does
/// nothing unless `started` is the snapshot that the ready `marker` names.
pub(super) fn after_ready(marker: &Value, started: &Path) -> io::Result<()> {
    let base = marker["cwd"].as_str().unwrap_or("/");
    let named = |key: &str| {
        let value = marker[key].as_str().filter(|value| !value.is_empty())?;
        Some(resolve(&Path::new(base).join(value)))
    };
    let (Some(original), Some(snapshot)) = (named("handoff"), named("handoff_snapshot")) else {
        return Ok(());
    };
    if resolve(started) != snapshot {
        return Ok(());
    }
    let sidecar = sidecar_of(&original);
    let mut sections = String::new();
    for (label, now, then) in [
        ("handoff", Some(original), Some(snapshot.clone())),
        ("card", named("card"), named("card_snapshot")),
    ] {
        let (Some(now), Some(then)) = (now, then) else {
            continue;
        };
        let Ok(before) = read(&then) else {
            continue;
        };
        let changed = match read(&now) {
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
            _ => Ok(()),
        };
    }
    let text = format!(
        "# Late notes: edited after ready; the restart started from {}\nready_handoff_sha256: {}\n{sections}",
        snapshot.display(),
        sha256_of(&snapshot).unwrap_or_default(),
    );
    atomic_write_private_in_existing_dir(&sidecar, text.as_bytes())
}

fn sidecar_of(original: &Path) -> PathBuf {
    let stem = original.file_stem().unwrap_or_default().to_string_lossy();
    original.with_file_name(format!("{stem}.late-notes.md"))
}

fn read(path: &Path) -> io::Result<String> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(READ_MAX)
        .read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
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
