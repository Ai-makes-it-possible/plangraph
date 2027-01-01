//! `plangraph host-profile show|set`: the owner changes the order, the free-space floor or the
//! exclusion of one drive in a host profile. Comments and every other line stay as they are, a
//! second setup run never undoes the change, and a change made against an older reading of the
//! file is refused.
use pg_worker_core::host_profile::{propose::listed_path, HostProfile};
use sha2::{Digest, Sha256};
use std::path::Path;
use toml_edit::{value, DocumentMut, Item};

pub(super) const USAGE: &str = "host-profile show PROFILE | host-profile set PROFILE DRIVE_PATH [--order N] [--min-free-gb N] [--exclude REASON | --include] [--expect HASH]";

/// What the owner asks for one drive.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Change {
    pub order: Option<usize>,
    pub min_free_gb: Option<u64>,
    pub exclude: Option<String>,
    pub include: bool,
    pub expect: Option<String>,
}

/// The reading of a file a change is made against: the first twelve hex digits of its digest.
pub(super) fn reading(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(6)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The arguments after `DRIVE_PATH`.
pub(super) fn parse_change(args: &[String]) -> Result<Change, String> {
    let mut change = Change::default();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut next = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--order" => {
                change.order = Some(next()?.parse().map_err(|_| "--order is a number")?);
            }
            "--min-free-gb" => {
                change.min_free_gb =
                    Some(next()?.parse().map_err(|_| "--min-free-gb is a number")?);
            }
            "--exclude" => change.exclude = Some(next()?.clone()),
            "--expect" => change.expect = Some(next()?.clone()),
            "--include" => change.include = true,
            other => return Err(format!("unknown option {other}")),
        }
    }
    if change.include && change.exclude.is_some() {
        return Err("--include and --exclude together".into());
    }
    Ok(change)
}

/// The text of the profile with `change` applied to the drive at `drive`; the text is a valid
/// profile again or the change is refused.
pub(super) fn apply(
    text: &str,
    home: &Path,
    drive: &str,
    change: &Change,
) -> Result<String, String> {
    if let Some(expect) = &change.expect {
        if *expect != reading(text) {
            return Err(format!(
                "stale: the file is now at {}, not {expect}; read it again",
                reading(text)
            ));
        }
    }
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|e| format!("profile is not TOML: {e}"))?;
    let wanted = listed_path(drive, home);
    let tables = doc
        .get_mut("drives")
        .and_then(Item::as_array_of_tables_mut)
        .ok_or("the profile lists no drives")?;
    let mut rows: Vec<(usize, i64, bool)> = tables
        .iter()
        .enumerate()
        .map(|(index, table)| {
            let path = table
                .get("path")
                .and_then(|p| p.as_str())
                .unwrap_or_default();
            let order = table.get("order").and_then(|o| o.as_integer()).unwrap_or(0);
            (index, order, listed_path(path, home) == wanted)
        })
        .collect();
    let target = rows
        .iter()
        .find(|row| row.2)
        .map(|row| row.0)
        .ok_or_else(|| format!("{drive} is not a drive of this profile"))?;
    if let Some(floor) = change.min_free_gb {
        tables.get_mut(target).ok_or("drive vanished")?["min_free_gb"] = value(floor as i64);
    }
    if let Some(reason) = &change.exclude {
        tables.get_mut(target).ok_or("drive vanished")?["exclude"] = value(reason.as_str());
    }
    if change.include {
        tables
            .get_mut(target)
            .ok_or("drive vanished")?
            .remove("exclude");
    }
    if let Some(place) = change.order {
        rows.sort_by_key(|row| (row.1, row.0));
        let moved = rows
            .iter()
            .position(|row| row.0 == target)
            .ok_or("drive vanished")?;
        let row = rows.remove(moved);
        rows.insert((place.max(1) - 1).min(rows.len()), row);
        for (position, row) in rows.iter().enumerate() {
            let order = position as i64 + 1;
            if row.1 != order {
                tables.get_mut(row.0).ok_or("drive vanished")?["order"] = value(order);
            }
        }
    }
    let changed = doc.to_string();
    HostProfile::parse(&changed)?;
    Ok(changed)
}

/// Write `text` over `path` after copying the old file beside it, through a temporary file in
/// the same folder so a reader never sees half a profile.
pub(super) fn replace(path: &Path, old: &str, text: &str) -> std::io::Result<()> {
    let backup = path.with_extension(format!("toml.before-set-{}", reading(old)));
    std::fs::write(&backup, old)?;
    let temp = path.with_extension("toml.new");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path)
}

/// One line per drive in order, and the reading a later `set --expect` must quote.
pub(super) fn show(text: &str, profile: &HostProfile) -> String {
    let mut drives: Vec<_> = profile.drives.iter().collect();
    drives.sort_by_key(|drive| drive.order);
    let mut out = format!("READING {}\n", reading(text));
    for drive in drives {
        out.push_str(&format!(
            "{} {} min_free_gb={}{}\n",
            drive.order,
            drive.path,
            drive.min_free_gb,
            drive
                .exclude
                .as_ref()
                .map_or_else(String::new, |why| format!(" EXCLUDED ({why})"))
        ));
    }
    out
}

#[cfg(test)]
mod tests;
