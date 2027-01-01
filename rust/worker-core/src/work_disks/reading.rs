//! The work drive the next writer would get, read without reserving it.
use super::{
    configured_list, start_demand, worktree_root, DiskSpace, FreeShare, Selection,
    HIGH_WATER_FREE_PERCENT, MIN_FREE_BYTES, WORKTREE_MOUNTS, WORKTREE_SELECTION,
};
use crate::{
    host_profile::{
        drive_policy::{free_share, Choice, DrivePolicy},
        WORKTREE_POLICY,
    },
    writer_start::{self, Intent, Role, Unbuilt},
};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

/// The variables that choose the worktree drive and its floor. Admission and the inventory read
/// these names, in this order, and no other.
pub const DRIVE_VARIABLES: [&str; 4] = [
    WORKTREE_MOUNTS,
    WORKTREE_POLICY,
    WORKTREE_SELECTION,
    "PLANGRAPH_DISK_MIN_FREE_PERCENT",
];

/// The drive variables that the user manager of this computer holds; no other name is taken.
/// A manager that cannot be asked before `deadline` holds none.
pub fn manager_drive_variables(deadline: Instant) -> BTreeMap<String, String> {
    let mut command = Command::new("systemctl");
    command.args(["--user", "show-environment"]);
    let limit = Duration::from_secs(5);
    let held = crate::host_command::output_before(&mut command, limit, Some(deadline));
    String::from_utf8_lossy(&held.unwrap_or_default())
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(name, _)| DRIVE_VARIABLES.contains(name))
        .filter_map(|(name, value)| Some((name.to_owned(), unquoted(value)?)))
        .collect()
}

/// A value as `show-environment` prints it: bare, or within `$'...'` with C escapes.
fn unquoted(value: &str) -> Option<String> {
    let Some(quoted) = value.strip_prefix("$'") else {
        return Some(value.to_owned());
    };
    let mut characters = quoted.strip_suffix('\'')?.chars();
    let mut plain = String::new();
    while let Some(character) = characters.next() {
        plain.push(match character {
            '\\' => match characters.next()? {
                'n' => '\n',
                't' => '\t',
                escaped @ ('\\' | '\'' | '"') => escaped,
                _ => return None,
            },
            character => character,
        });
    }
    Some(plain)
}

impl DiskSpace {
    /// The free bytes that a byte floor and a free percentage keep back on this filesystem.
    pub fn required_free(self, min_bytes: u64, min_percent: u8) -> u64 {
        let share = (u128::from(self.total) * u128::from(min_percent)).div_ceil(100);
        min_bytes.max(u64::try_from(share).unwrap_or(u64::MAX))
    }
}

/// The free share and the drive policy, generated or legacy, of a list of `count` mounts.
pub(super) fn drive_rules(
    count: usize,
    percent: Option<&OsStr>,
    policy: Option<&OsStr>,
    rule: Selection,
    choice: &Choice,
) -> io::Result<(FreeShare, Option<DrivePolicy>)> {
    let policy = policy
        .map(|value| DrivePolicy::parse(value, count))
        .transpose()?;
    let share = free_share(percent, policy.is_some(), choice.new_writer)?;
    let policy = policy.or_else(|| DrivePolicy::legacy(rule));
    Ok((share, policy.map(|policy| choice.apply(policy))))
}

/// One work drive and the free bytes that admission keeps back on it.
#[derive(Clone, Debug)]
pub struct DriveReading {
    /// The mount of the drive, as the drive list names it.
    pub mount: PathBuf,
    pub space: DiskSpace,
    pub required_free: u64,
}

/// Read the work drive that the next writer would take beside the `unbuilt` ones, by the drive
/// variables of this process, or by those `fallback` gives where it has none. It is the choice
/// of [`writer_start::next_work_drive`], with no round-robin turn. Where that refuses every
/// drive, a mounted one is reported, with less free than it requires. `None` means no drive
/// list; an error, no drive to read.
pub fn next_writer_drive(
    fallback: impl FnOnce() -> BTreeMap<String, String>,
    unbuilt: &[Unbuilt],
    sample: impl FnMut(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<DriveReading>> {
    let own = DRIVE_VARIABLES
        .iter()
        .any(|name| env::var_os(name).is_some());
    let other = if own { BTreeMap::new() } else { fallback() };
    let lookup = |name: &str| {
        if own || !DRIVE_VARIABLES.contains(&name) {
            env::var_os(name)
        } else {
            other.get(name).map(OsString::from)
        }
    };
    let [mounts, policy, selection, percent] = DRIVE_VARIABLES.map(lookup);
    let Some(mounts) = configured_list(mounts.as_deref()) else {
        if policy.is_some() {
            return Err(io::Error::other(
                "disk_low: generated worktree policy has no mount list",
            ));
        }
        return Ok(None);
    };
    let seen = RefCell::new(Vec::new());
    let sample = RefCell::new(sample);
    let selected = writer_start::next_work_drive(&lookup, unbuilt, Intent::Ask, |mount| {
        let space = (sample.borrow_mut())(mount)?;
        seen.borrow_mut().push((mount.to_path_buf(), space));
        Ok(space)
    });
    // The floor of each drive, as that choice reads the same variables.
    let rule = Selection::of_order(selection.and_then(|v| v.into_string().ok()));
    let choice = Choice {
        new_writer: true,
        preview: true,
        unheld: false,
        state: None,
    };
    let (percent, policy) = (percent.as_deref(), policy.as_deref());
    let (share, policy) = drive_rules(mounts.len(), percent, policy, rule, &choice)?;
    let required = |mount: &Path, space: DiskSpace| {
        let index = mounts.iter().position(|path| path == mount);
        let floor = policy
            .as_ref()
            .zip(index)
            .map_or(MIN_FREE_BYTES, |(policy, i)| policy.floor(i));
        let writers = writer_start::writers_on(unbuilt, &mounts, mount, Role::Work);
        share.required_free(space, floor).max(start_demand(
            space.total,
            writers,
            HIGH_WATER_FREE_PERCENT,
        ))
    };
    let mut seen = seen.into_inner().into_iter();
    let (mount, space) = match selected {
        Ok(Some((root, space))) => seen
            .find_map(|(mount, _)| (worktree_root(&mount) == root).then_some((mount, space)))
            .ok_or_else(|| io::Error::other("work drive path unavailable"))?,
        Ok(None) => return Ok(None),
        // A mounted drive below what it is asked for still says how full it is.
        Err(refusal) => seen
            .find(|(mount, space)| space.total > 0 && space.free < required(mount, *space))
            .ok_or(refusal)?,
    };
    let required_free = required(&mount, space);
    Ok(Some(DriveReading {
        mount,
        space,
        required_free,
    }))
}
