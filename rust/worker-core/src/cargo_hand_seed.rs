//! Bounded preparation and publication of registry artifacts for hand writers.
use super::{hold_cargo_locks, is_seed_scratch_name, MAX_SEED_BYTES, SEED_PREFIX, SEED_SUFFIX};
use crate::{
    cargo_build_target::{
        native_directory, writer_seed_floor, BuildMountProbe, MountProbe, Placement,
    },
    cargo_cache::{try_mounted_lease, BuildMount, CacheLease},
    cargo_pool,
    disk_runtime::fd_path,
    hand_writer_output::{directory_at, open_owned_directory, rename},
};
use std::{
    fs::{self, File},
    io,
    path::Path,
    sync::{mpsc, Arc},
    thread,
    time::{Duration, Instant},
};

#[path = "cargo_hand_seed_artifacts.rs"]
mod artifacts;

const PROFILES: [&str; 2] = ["debug", "release"];
const COPY_LIMIT: Duration = Duration::from_secs(5);
// Keep space for block rounding, directory entries, and filesystem bookkeeping.
const ALLOCATION_MARGIN: u64 = 16 << 20;

/// How much reuse was available when preparing the target.
pub enum HandSeed {
    Cold,
    Warm,
    Seeded(u64),
}

/// Prepare artifacts under the existing target's access policy and publish completed profiles.
pub fn seed_hand_target(pin: &Placement, target: &Path, home: Option<&Path>) -> HandSeed {
    let pin = pin.clone();
    let target = target.to_owned();
    let registry = home.map(|home| home.join("registry/src"));
    let end = Instant::now() + COPY_LIMIT;
    prepare_until(
        end,
        move || prepare(&pin, &target, registry.as_deref(), end),
        |prepared| match prepared {
            Ok(Preparation::Warm) => HandSeed::Warm,
            Ok(Preparation::Staged(seed)) => seed.publish(end),
            _ => HandSeed::Cold,
        },
    )
    .unwrap_or(HandSeed::Cold)
}

/// Keep copying and scratch cleanup off the launcher. Publish only a timely result.
fn prepare_until<T: Send + Sync + 'static, R>(
    end: Instant,
    prepare: impl FnOnce() -> T + Send + 'static,
    publish: impl FnOnce(&T) -> R,
) -> Option<R> {
    let (send, receive) = mpsc::sync_channel(0);
    let (release, wait) = mpsc::channel::<()>();
    thread::Builder::new()
        .name("hand-cargo-seed".into())
        .spawn(move || {
            let staged = Arc::new(prepare());
            if send.send(Arc::clone(&staged)).is_ok() {
                let _ = wait.recv();
            }
        })
        .ok()?;
    let staged = receive
        .recv_timeout(end.saturating_duration_since(Instant::now()))
        .ok()?;
    in_time(end).ok()?;
    let result = publish(&staged);
    drop(staged);
    drop(release);
    Some(result)
}

enum Preparation {
    Cold,
    Warm,
    Staged(Staged),
}

struct Staged {
    // Keep the destination descriptor alive until TempDir has removed its scratch.
    _scratch: tempfile::TempDir,
    stage: File,
    destination: File,
    _seed_lock: CacheLease,
    bytes: [u64; PROFILES.len()],
}

impl Staged {
    /// Move completed profiles into the same directory inode without overwriting a cold writer.
    fn publish(&self, end: Instant) -> HandSeed {
        match populated(&fd_path(&self.destination)) {
            Ok(true) => return HandSeed::Warm,
            Ok(false) => (),
            Err(_) => return HandSeed::Cold,
        }
        let mut bytes = 0;
        for (profile, size) in PROFILES.into_iter().zip(self.bytes) {
            let name = Path::new(profile);
            if size != 0
                && in_time(end).is_ok()
                && rename(&self.stage, name, &self.destination, name).is_ok()
            {
                bytes += size;
            }
        }
        if bytes == 0 {
            HandSeed::Cold
        } else {
            HandSeed::Seeded(bytes)
        }
    }
}

/// Serialize empty-target checks and copies while leaving the regular shared writer lease alone.
pub(super) fn lock_target(dir: &File) -> io::Result<Option<CacheLease>> {
    CacheLease::try_exclusive_file(dir.try_clone()?)
}

/// Only reserved scratch directories are invisible to the empty-target check.
fn populated(dir: &Path) -> io::Result<bool> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !is_seed_scratch_name(&entry.file_name()) || !entry.file_type()?.is_dir() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Stage one eligible donor without exposing any files in Cargo's build profiles.
fn prepare(
    pin: &Placement,
    target: &Path,
    registry: Option<&Path>,
    end: Instant,
) -> io::Result<Preparation> {
    let mount = BuildMount::open(pin)?;
    let destination = match &mount {
        Some(mount) => mount.directory(target)?,
        None => open_owned_directory(target)?,
    };
    let seed_lock = lock_target(&destination);
    let target = fd_path(&destination);
    if populated(&target)? {
        return Ok(Preparation::Warm);
    }
    let Some(seed_lock) = seed_lock? else {
        return Ok(Preparation::Cold);
    };
    let Some(registry) = registry else {
        return Ok(Preparation::Cold);
    };
    let sample = target.as_path();
    let space = BuildMountProbe.sample(sample)?.validate()?;
    let floor = writer_seed_floor(pin, space)?.saturating_add(ALLOCATION_MARGIN);
    if space.free <= floor {
        return Ok(Preparation::Cold);
    }
    let registry = registry.canonicalize()?;
    let logical = cargo_pool::pool_root(&pin.primary)?;
    let root = native_directory(&logical)?;
    let pool = if let Some(mount) = mount.as_ref().filter(|_| root == logical) {
        let parent = mount.directory(root.parent().unwrap())?;
        directory_at(&parent, Path::new(root.file_name().unwrap()))?
    } else {
        open_owned_directory(&root)?
    };
    let mut slots = Vec::new();
    for entry in fs::read_dir(fd_path(&pool))? {
        in_time(end)?;
        let entry = entry?;
        let name = entry.file_name();
        let kind = entry.file_type()?;
        if (kind.is_dir() || kind.is_symlink())
            && cargo_pool::pool_slot_name(&name)
            && !cargo_pool::is_review_slot(Path::new(&name))
        {
            slots.push(name);
        }
    }
    slots.sort_unstable();
    for slot in slots {
        in_time(end)?;
        let Ok((source, _lease)) = donor(&pool, Path::new(&slot)) else {
            continue;
        };
        let source = fd_path(&source);
        let Some(_locks) = hold_cargo_locks(&source) else {
            continue;
        };
        let mut budget = Budget {
            sample,
            floor,
            end,
            left: BuildMountProbe
                .sample(sample)?
                .free
                .saturating_sub(floor)
                .min(MAX_SEED_BYTES),
        };
        budget.check(0)?;
        let scratch = crate::run::record_io::private_temp_dir(&target, SEED_PREFIX, SEED_SUFFIX)?;
        let stage = directory_at(&destination, Path::new(scratch.path().file_name().unwrap()))?;
        let Ok(bytes) = artifacts::copy_profiles(&source, &fd_path(&stage), &registry, &mut budget)
        else {
            continue;
        };
        if bytes == [0; PROFILES.len()] {
            continue;
        }
        in_time(end)?;
        pin.revalidate()?;
        return Ok(Preparation::Staged(Staged {
            _scratch: scratch,
            stage,
            destination,
            _seed_lock: seed_lock,
            bytes,
        }));
    }
    Ok(Preparation::Cold)
}

/// Resolve approved relocations, then lease alongside the same anchored directory we read.
fn donor(pool: &File, name: &Path) -> io::Result<(File, CacheLease)> {
    let slot = fd_path(pool).join(name);
    if slot.symlink_metadata()?.is_symlink() {
        let physical = native_directory(&slot)?;
        let parent = open_owned_directory(physical.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        let name = physical.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        lease_donor(&parent, Path::new(name))
    } else {
        lease_donor(pool, name)
    }
}

/// Hold the slot's shared lease before opening its anchored contents.
fn lease_donor(parent: &File, name: &Path) -> io::Result<(File, CacheLease)> {
    let slot = fd_path(parent).join(name);
    let lease = try_mounted_lease(&slot, false)?.ok_or(io::ErrorKind::WouldBlock)?;
    Ok((directory_at(parent, name)?, lease))
}

/// Check the copy deadline between filesystem operations.
fn in_time(end: Instant) -> io::Result<()> {
    if Instant::now() >= end {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}

struct Budget<'a> {
    sample: &'a Path,
    floor: u64,
    end: Instant,
    left: u64,
}

impl Budget<'_> {
    /// Reserve logical bytes against both the copy cap and a fresh filesystem reading.
    fn check(&self, bytes: u64) -> io::Result<()> {
        in_time(self.end)?;
        let free = BuildMountProbe.sample(self.sample)?.free;
        if bytes > self.left || bytes > free.saturating_sub(self.floor) || free <= self.floor {
            return Err(io::ErrorKind::StorageFull.into());
        }
        in_time(self.end)
    }
}

#[cfg(test)]
#[path = "cargo_hand_seed_tests.rs"]
mod tests;
