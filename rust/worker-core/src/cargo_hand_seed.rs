//! Registry library artifacts for an empty hand writer target.
use super::{hold_cargo_locks, MAX_SEED_BYTES};
use crate::{
    cargo_build_target::Placement,
    cargo_cache::{try_shared_lease, BuildMount},
    cargo_pool, disk_runtime,
};
use std::{
    fs::{self, File},
    io,
    os::unix::fs::MetadataExt,
    path::Path,
};

/// Stage one idle slot's registry libraries and replace the target only while it is empty.
pub fn seed_hand_target(
    pin: &Placement,
    mount: Option<&BuildMount>,
    target: &Path,
    registry: &Path,
    floor: u64,
) -> io::Result<u64> {
    let parent = target.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let anchor = mount.map(|mount| mount.directory(parent)).transpose()?;
    let anchored = anchor.as_ref().map(disk_runtime::fd_path);
    let parent = anchored.as_deref().unwrap_or(parent);
    let destination = parent.join(target.file_name().unwrap());
    let metadata = match destination.symlink_metadata() {
        Ok(meta) if meta.is_dir() && fs::read_dir(&destination)?.next().is_none() => Some(meta),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        _ => return Ok(0),
    };
    let budget = disk_runtime::disk_usage(parent)?
        .saturating_sub(floor)
        .min(MAX_SEED_BYTES);
    if budget == 0 {
        return Ok(0);
    }
    let registry = registry.canonicalize()?;
    for source in cargo_pool::try_pool_slots(&pin.primary)?
        .into_iter()
        .skip(1)
    {
        if cargo_pool::is_review_slot(&source) {
            continue;
        }
        let Ok(Some(lease)) = try_shared_lease(&source) else {
            continue;
        };
        let Some(locks) = hold_cargo_locks(&source) else {
            continue;
        };
        let staging = crate::run::record_io::private_temp_dir(parent, ".hand-seed-", ".tmp")?;
        let mut left = budget;
        for profile in ["debug", "release"] {
            copy_profile(
                &source.join(profile),
                &staging.path().join(profile),
                &registry,
                &mut left,
            )?;
        }
        drop((locks, lease));
        if left == budget {
            continue;
        }
        if let Some(meta) = metadata {
            let staged = staging.path().metadata()?;
            if (staged.uid(), staged.gid()) != (meta.uid(), meta.gid())
                || meta.mode() & 0o700 != 0o700
            {
                return Ok(0);
            }
            fs::set_permissions(staging.path(), meta.permissions())?;
        }
        pin.revalidate()?;
        // A concurrent writer can start cold. Its populated target defeats the rename.
        fs::rename(staging.path(), destination)?;
        let _ = staging.keep();
        return Ok(budget - left);
    }
    Ok(0)
}

/// Walk Cargo's per-crate layout without following directory symlinks.
fn directories(path: &Path) -> impl Iterator<Item = fs::DirEntry> {
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
}

/// Copy a library unit only when its rustc dep-info identifies a registry crate.
fn copy_profile(source: &Path, staging: &Path, registry: &Path, left: &mut u64) -> io::Result<()> {
    let build = source.join("build");
    if !real_dir(source) || !real_dir(&build) {
        return Ok(());
    }
    for unit in directories(&build).flat_map(|package| directories(&package.path())) {
        let path = unit.path();
        let fingerprint = path.join("fingerprint");
        if !real_dir(&fingerprint) || !real_dir(&path.join("out")) {
            continue;
        }
        let hash = unit.file_name();
        let Some(hash) = hash.to_str() else { continue };
        for entry in fs::read_dir(&fingerprint)? {
            let name = entry?.file_name();
            let Some(lib) = name.to_str().and_then(|s| s.strip_prefix("lib-")) else {
                continue;
            };
            if !lib.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
                continue;
            }
            let dep = format!("out/{lib}-{hash}.d");
            let dep_info = path.join(&dep);
            if !dep_info.symlink_metadata().is_ok_and(|m| m.is_file())
                || registry_package(&dep_info, registry).is_none()
            {
                continue;
            }
            for file in [
                dep,
                format!("out/lib{lib}-{hash}.rlib"),
                format!("out/lib{lib}-{hash}.rmeta"),
                format!("out/lib{lib}-{hash}.so"),
                format!("fingerprint/lib-{lib}"),
                format!("fingerprint/lib-{lib}.json"),
                format!("fingerprint/dep-lib-{lib}"),
                "fingerprint/invoked.timestamp".into(),
            ] {
                let from = path.join(file);
                let Ok(meta) = from.symlink_metadata() else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                *left = left
                    .checked_sub(meta.len())
                    .ok_or(io::ErrorKind::StorageFull)?;
                let to = staging.join(from.strip_prefix(source).unwrap());
                fs::create_dir_all(to.parent().unwrap())?;
                // Seed artifact data without importing the donor's file permissions.
                let mut artifact = File::create(to)?;
                io::copy(&mut File::open(from)?, &mut artifact)?;
                // Cargo compares the copied output and fingerprint timestamps.
                artifact.set_modified(meta.modified()?)?;
            }
        }
    }
    Ok(())
}

/// Exclude symlinked artifact trees.
fn real_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// rustc writes the crate root first. Require an unpacked package under this Cargo home.
fn registry_package(dep_info: &Path, registry: &Path) -> Option<()> {
    let info = fs::read_to_string(dep_info).ok()?;
    let (_, inputs) = info.lines().next()?.split_once(": ")?;
    let source = Path::new(inputs.split_ascii_whitespace().next()?);
    if !source.is_absolute() {
        return None;
    }
    let source = source.canonicalize().ok()?;
    let relative = source.strip_prefix(registry).ok()?;
    let package: std::path::PathBuf = relative.components().take(2).collect();
    (relative != package && registry.join(package).join(".cargo-ok").is_file()).then_some(())
}
