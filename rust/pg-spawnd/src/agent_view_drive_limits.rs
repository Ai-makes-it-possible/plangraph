//! Associate profile reserves and WSL backing drives before a disk name is published.

use super::{holder, mount_name, plain, Mount};
use pg_worker_core::host_profile::{home_form, propose::backing_letter, Drive};
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::Instant,
};

pub(super) struct DriveContext<'a> {
    pub(super) drives: &'a dyn Fn() -> Vec<Drive>,
    pub(super) wsl: bool,
    pub(super) exists: fn(&Path) -> bool,
}

pub(super) struct DriveLimit {
    pub(super) floor: Option<u64>,
    pub(super) backing: Option<char>,
    pub(super) unknown: bool,
}

/// Expand a profile path exactly where the home-relative prefix is used.
fn profile_path(drive: &Drive, home: &Path) -> PathBuf {
    let path = home_form(&drive.path);
    path.strip_prefix("$HOME/")
        .map_or_else(|| PathBuf::from(&path), |relative| home.join(relative))
}

/// A subdirectory can share a data mount. The root fallback cannot identify an unmounted drive.
fn resolve(
    disk: Option<(usize, &Path)>,
    path: &Path,
    drive: &Drive,
    wsl: bool,
    exists: fn(&Path) -> bool,
) -> Option<(usize, Option<mpsc::Receiver<bool>>)> {
    let (disk, mount) = disk?;
    if path == mount {
        return Some((disk, None));
    }
    if mount == Path::new("/") || drive.wsl.is_some() || (wsl && backing_letter(path).is_some()) {
        return None;
    }
    let path = path.to_owned();
    let (sent, answer) = mpsc::channel();
    thread::spawn(move || {
        let _ = sent.send(exists(&path));
    });
    Some((disk, Some(answer)))
}

/// Match profile paths to their deepest mount and describe each locally backed WSL disk.
pub(super) fn limits(
    mounts: &[Mount],
    table: &str,
    home: &Path,
    context: &DriveContext<'_>,
    drives: &[Drive],
    until: Instant,
) -> (Vec<DriveLimit>, Vec<(String, &'static str)>) {
    let mount_points: Vec<PathBuf> = table
        .lines()
        .filter_map(|line| line.split_ascii_whitespace().nth(1))
        .map(|point| PathBuf::from(plain(point)))
        .collect();
    let candidates: Vec<_> = drives
        .iter()
        .map(|drive| {
            let path = profile_path(drive, home);
            let disk = holder(mounts, &path).filter(|(_, mount)| {
                !mount_points.iter().any(|point| {
                    point != *mount && point.starts_with(mount) && path.starts_with(point)
                })
            });
            let found = resolve(disk, &path, drive, context.wsl, context.exists);
            (drive, path, found)
        })
        .collect();
    let mut profiles = vec![Vec::new(); mounts.len()];
    let mut absent = Vec::new();
    for (drive, path, found) in candidates {
        if let Some((index, answer)) = found {
            match answer.map(|rx| rx.recv_timeout(until.saturating_duration_since(Instant::now())))
            {
                None | Some(Ok(true)) => {
                    profiles[index].push(drive);
                    continue;
                }
                Some(Err(_)) => {
                    absent.push((mount_name(&path, home), "timeout"));
                    continue;
                }
                Some(Ok(false)) => {}
            }
        }
        absent.push((mount_name(&path, home), "missing"));
    }
    let limits = mounts
        .iter()
        .zip(profiles)
        .map(|(mount, profiles)| {
            let guest = context.wsl && mount.linux;
            let backing = guest.then(|| backing(mount, &profiles)).flatten();
            DriveLimit {
                floor: profiles.iter().map(|drive| drive.min_free_gb).max(),
                backing,
                unknown: guest && backing.is_none(),
            }
        })
        .collect();
    (limits, absent)
}

/// Accept one backing letter, preferring the configured VHDX over the mount names.
fn backing(mount: &Mount, profiles: &[&Drive]) -> Option<char> {
    let mut letters: BTreeSet<_> = profiles
        .iter()
        .filter_map(|drive| drive.wsl.as_ref()?.vhdx.chars().next())
        .map(|letter| letter.to_ascii_uppercase())
        .collect();
    if letters.is_empty() {
        letters.extend(
            mount
                .all
                .iter()
                .filter_map(|path| backing_letter(path))
                .map(|letter| letter.to_ascii_uppercase()),
        );
    }
    (letters.len() == 1).then(|| *letters.first().expect("one letter"))
}

/// Attach available space from the matching Windows mount, keeping the guest's free space.
pub(super) fn cap(rows: &mut [Value]) {
    let mut windows = HashMap::new();
    for row in rows.iter() {
        if let Some(letter) = row["windows_drive"].as_str() {
            windows
                .entry(letter.to_owned())
                .and_modify(|free| *free = None)
                .or_insert_with(|| row["free_gb"].as_f64());
        }
    }
    for row in rows {
        let usable = row["backing_drive"]
            .as_str()
            .and_then(|letter| windows.get(letter).copied().flatten())
            .zip(row["free_gb"].as_f64())
            .map(|(windows, guest)| windows.min(guest));
        row["usable_free_gb"] = json!(usable);
    }
}
