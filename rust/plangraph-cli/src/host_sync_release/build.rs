//! Build release artifacts in the admitted shared target and publish them atomically.
use super::{executable, explicit_target, is_executable, plan::Binary};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

/// Build from `source` and hold the target lease through artifact publication.
pub(super) fn with_artifacts<T>(
    repo: &Path,
    source: &Path,
    cargo: &Path,
    args: &[String],
    use_artifacts: impl FnOnce(&Path) -> io::Result<T>,
) -> io::Result<T> {
    let pin = pg_worker_core::cargo_build_target::resolve_child()?;
    let expected = absolute_target(&pin.primary)?;
    let explicit = absolute_target(&explicit_target(repo)?)?;
    let target = pg_worker_core::cargo_cache::require_writer_target(
        repo,
        Some(explicit.as_os_str()),
        &expected,
    )?;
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
pub(super) fn publish(source: &Path, destination: &Path) -> io::Result<String> {
    let mut staged = tempfile::NamedTempFile::new_in(destination.parent().unwrap())?;
    let mut input = fs::File::open(source)?;
    let mut digest = Sha256::new();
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        staged
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    staged.as_file().sync_all()?;
    staged.persist(destination).map_err(|err| err.error)?;
    if !is_executable(destination) {
        return Err(io::Error::other(format!(
            "{} is not executable",
            destination.display()
        )));
    }
    Ok(format!("{:x}", digest.finalize()))
}
