//! Build release artifacts in the admitted shared target and publish them atomically.
use super::{executable, explicit_target, is_executable, plan::Binary};
#[cfg(target_os = "linux")]
#[path = "disk_admission.rs"]
mod disk_admission;
use crate::{atomic, deploy_manifest::stamp::sha256_file};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

/// Use the pinned candidate source under a private detached worktree, cleaning it on exit.
pub(super) fn with_source_at<T>(
    repo: &Path,
    head: &str,
    operation: impl FnOnce(&Path) -> io::Result<T>,
) -> io::Result<T> {
    let staging = tempfile::tempdir()?;
    let source = staging.path().join("candidate");
    let path = source
        .to_str()
        .ok_or_else(|| io::Error::other("candidate path is not UTF-8"))?;
    super::git(repo, &["worktree", "add", "--detach", path, head])?;
    let result = operation(&source);
    let cleanup = super::git(repo, &["worktree", "remove", "--force", path]);
    let value = result?;
    cleanup?;
    Ok(value)
}

/// Build from `source` and hold the target lease through artifact publication.
pub(super) fn with_artifacts<T>(
    repo: &Path,
    source: &Path,
    cargo: &Path,
    args: &[String],
    use_artifacts: impl FnOnce(&Path) -> io::Result<T>,
) -> io::Result<T> {
    let (pin, target) = target_with(repo, || {
        use pg_worker_core::cargo_build_target::resolve_child;
        #[cfg(target_os = "linux")]
        {
            disk_admission::admit_with_reclaim(
                resolve_child,
                pg_worker_core::disk_hygiene::reap_finished_targets,
            )
        }
        #[cfg(not(target_os = "linux"))]
        resolve_child()
    })?;
    #[cfg(target_os = "linux")]
    let _lease = pg_worker_core::cargo_cache::build_writer_lease(&pin, &target)?;
    let mut build = Command::new(cargo);
    build
        .current_dir(source.join("rust"))
        .args(args)
        .env("CARGO_TARGET_DIR", &target)
        .env("CARGO_BUILD_BUILD_DIR", &target);
    pin.revalidate()?;
    let status = build.status()?;
    if !status.success() {
        return Err(io::Error::other(format!("release build: {status}")));
    }
    use_artifacts(&target.join("release"))
}

/// Refuse an incomplete build before changing any installed binaries.
pub(super) fn verify_artifacts(artifacts: &Path, binaries: &[Binary]) -> io::Result<()> {
    for (_, name) in binaries {
        let path = artifacts.join(executable(name));
        if !is_executable(&path) {
            return Err(io::Error::other(format!(
                "missing build artifact {}",
                path.display()
            )));
        }
    }
    Ok(())
}

/// Resolve and validate a local build target without creating or leasing it.
pub(super) fn target(
    repo: &Path,
) -> io::Result<(pg_worker_core::cargo_build_target::Placement, PathBuf)> {
    target_with(repo, pg_worker_core::cargo_build_target::preview_child)
}

/// Validate the configured Cargo target against the selected placement.
fn target_with(
    repo: &Path,
    resolve: impl FnOnce() -> io::Result<pg_worker_core::cargo_build_target::Placement>,
) -> io::Result<(pg_worker_core::cargo_build_target::Placement, PathBuf)> {
    let pin = resolve()?;
    let expected = absolute_target(&pin.primary)?;
    let explicit = absolute_target(&explicit_target(repo)?)?;
    let target = pg_worker_core::cargo_cache::require_writer_target(
        repo,
        Some(explicit.as_os_str()),
        &expected,
    )?;
    Ok((pin, target))
}

/// Resolve an admitted target with any existing symlinks before validating its placement.
fn absolute_target(path: &Path) -> io::Result<PathBuf> {
    let mut target = PathBuf::new();
    for part in path.components() {
        if part == std::path::Component::ParentDir {
            target.pop();
        } else {
            target.push(part);
            if target.is_absolute() && target.try_exists()? {
                target = target.canonicalize()?;
            }
        }
    }
    Ok(target)
}

/// Publish one executable by same-directory replacement and return the installed digest.
pub(super) fn publish(
    source: &Path,
    destination: &Path,
    expected: Option<&str>,
) -> io::Result<String> {
    // Replacing identical bytes would leave every running copy on a deleted file.
    if fs::symlink_metadata(destination).is_ok_and(|meta| meta.is_file())
        && is_executable(destination)
    {
        let digest = sha256_file(source).map_err(io::Error::other)?;
        if expected.is_none_or(|expected| expected == digest)
            && sha256_file(destination).is_ok_and(|installed| installed == digest)
        {
            return Ok(digest);
        }
    }
    let mut input = fs::File::open(source)?;
    let mut digest = Sha256::new();
    let mut installed_digest = String::new();
    atomic::publish_executable_with(destination, |staged| {
        let mut buffer = [0; 64 * 1024];
        loop {
            let count = input.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            let bytes = &buffer[..count];
            staged.write_all(bytes)?;
            digest.update(bytes);
        }
        installed_digest = format!("{:x}", digest.finalize());
        if expected.is_some_and(|expected| expected != installed_digest) {
            return Err(io::Error::other(format!(
                "build artifact changed: {}",
                source.display()
            )));
        }
        Ok(())
    })?;
    if !is_executable(destination) {
        return Err(io::Error::other(format!(
            "{} is not executable",
            destination.display()
        )));
    }
    Ok(installed_digest)
}
