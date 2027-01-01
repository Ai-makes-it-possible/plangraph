//! Build release artifacts in the admitted shared target and publish them atomically.
use super::{executable, explicit_target, is_executable, plan::Binary};
#[cfg(target_os = "linux")]
#[path = "disk_admission.rs"]
mod disk_admission;
use crate::atomic;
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

/// How long a release build waits for another process to give up the target's lease. The unit
/// allows 45 minutes in all; the rest is left for the build.
#[cfg(target_os = "linux")]
const LEASE_WAIT: std::time::Duration = std::time::Duration::from_secs(20 * 60);
#[cfg(target_os = "linux")]
const LEASE_POLL: std::time::Duration = std::time::Duration::from_secs(5);

/// Take what `take` returns, trying again every `poll` while it is refused with `WouldBlock`
/// (another process holds the cache) until `wait` has passed. The holder named by the refusal
/// is written to the log when the wait starts and once a minute after. Any other error and the
/// refusal at the end of the wait are returned as they are.
#[cfg(target_os = "linux")]
fn wait_while_held<T>(
    mut take: impl FnMut() -> io::Result<T>,
    wait: std::time::Duration,
    poll: std::time::Duration,
) -> io::Result<T> {
    let start = std::time::Instant::now();
    let mut told = None::<std::time::Instant>;
    loop {
        match take() {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock && start.elapsed() < wait => {
                if told.is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(60)) {
                    eprintln!("WAIT host-sync cargo target: {error}");
                    told = Some(std::time::Instant::now());
                }
                std::thread::sleep(poll);
            }
            other => return other,
        }
    }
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
        use pg_worker_core::cargo_build_target::{resolve_child_in, Checkout};
        #[cfg(target_os = "linux")]
        {
            disk_admission::admit_with_reclaim(
                || resolve_child_in(Checkout::At(source)),
                pg_worker_core::disk_hygiene::reap_finished_targets,
            )
        }
        #[cfg(not(target_os = "linux"))]
        resolve_child_in(Checkout::At(source))
    })?;
    #[cfg(target_os = "linux")]
    let _lease = wait_while_held(
        || pg_worker_core::cargo_cache::build_writer_lease(&pin, &target),
        LEASE_WAIT,
        LEASE_POLL,
    )?;
    let mut build = Command::new(cargo);
    build
        .current_dir(source.join("rust"))
        .args(args)
        .env("CARGO_TARGET_DIR", &target)
        .env("CARGO_BUILD_BUILD_DIR", &target);
    pg_worker_core::priority::apply(&mut build, pg_worker_core::priority::Class::BUILD);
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
    let explicit = absolute_target(&explicit_target(repo)?)?;
    let target = admitted_target(repo, &pin, &explicit)?;
    Ok((pin, target))
}

/// The placement's target, when the unit's `explicit` target names it or the same place on
/// another build drive of the host: a host with several drives builds where the placement chose,
/// whichever drive its unit file names. Any other value is refused as before.
fn admitted_target(
    repo: &Path,
    pin: &pg_worker_core::cargo_build_target::Placement,
    explicit: &Path,
) -> io::Result<PathBuf> {
    let expected = absolute_target(&pin.primary)?;
    let named = if sibling_drive_target(pin, explicit)? {
        expected.as_path()
    } else {
        explicit
    };
    pg_worker_core::cargo_cache::require_writer_target(repo, Some(named.as_os_str()), &expected)
}

/// Whether `explicit` is the placement's target path on one of the other build drives sampled
/// with it.
fn sibling_drive_target(
    pin: &pg_worker_core::cargo_build_target::Placement,
    explicit: &Path,
) -> io::Result<bool> {
    let Some(mount) = &pin.mount else {
        return Ok(false);
    };
    let Ok(suffix) = pin.primary.strip_prefix(mount) else {
        return Ok(false);
    };
    for sample in pin.samples.iter().flatten() {
        if sample.eligible == Some(false) || sample.mount == *mount {
            continue;
        }
        if absolute_target(&sample.mount.join(suffix))? == explicit {
            return Ok(true);
        }
    }
    Ok(false)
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

#[cfg(test)]
mod tests {
    use super::*;
    use pg_worker_core::cargo_build_target::{Placement, Sample};

    fn sample(mount: &Path, eligible: bool) -> Sample {
        Sample {
            mount: mount.to_path_buf(),
            eligible: Some(eligible),
            ..Sample::default()
        }
    }

    /// A placement on the drive `chosen` of two, with the build folder `plangraph/cargo-target`.
    fn placement(chosen: &Path, other: &Path, other_eligible: bool) -> Placement {
        Placement {
            schema: 1,
            primary: chosen.join("plangraph/cargo-target"),
            mount: Some(chosen.to_path_buf()),
            samples: Some(vec![sample(chosen, true), sample(other, other_eligible)]),
            ..Placement::default()
        }
    }

    fn checkout(dir: &Path) -> PathBuf {
        let repo = dir.join("checkout");
        fs::create_dir_all(repo.join(".git")).unwrap();
        repo
    }

    /// The unit names the first drive and the placement chose the second: the build goes to the
    /// second drive instead of being refused.
    #[test]
    fn a_unit_target_on_another_build_drive_builds_where_the_placement_chose() {
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("a"), dir.path().join("b"));
        let pin = placement(&second, &first, true);
        let unit = first.join("plangraph/cargo-target");
        let target = admitted_target(&checkout(dir.path()), &pin, &unit).unwrap();
        assert_eq!(target, second.join("plangraph/cargo-target"));
    }

    #[test]
    fn the_unit_target_on_the_chosen_drive_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("a"), dir.path().join("b"));
        let pin = placement(&first, &second, true);
        let unit = first.join("plangraph/cargo-target");
        let target = admitted_target(&checkout(dir.path()), &pin, &unit).unwrap();
        assert_eq!(target, unit);
    }

    /// A target that is no drive's build folder, a drive the placement skipped, and a target
    /// inside the checkout stay refused.
    #[test]
    fn a_target_on_no_listed_drive_is_still_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("a"), dir.path().join("b"));
        let repo = checkout(dir.path());
        let pin = placement(&second, &first, true);
        let elsewhere = dir.path().join("c/plangraph/cargo-target");
        let error = admitted_target(&repo, &pin, &elsewhere).unwrap_err();
        assert!(
            error.to_string().contains("must match the configured"),
            "{error}"
        );
        let skipped = placement(&second, &first, false);
        let unit = first.join("plangraph/cargo-target");
        let error = admitted_target(&repo, &skipped, &unit).unwrap_err();
        assert!(
            error.to_string().contains("must match the configured"),
            "{error}"
        );
        let inside = repo.join("target");
        let error = admitted_target(&repo, &pin, &inside).unwrap_err();
        assert!(
            error.to_string().contains("overlaps the checkout"),
            "{error}"
        );
    }

    /// A target held by another process is waited for; the refusal at the end of the wait and any
    /// other error come back unchanged.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_held_cache_is_waited_for_until_it_is_free_or_the_wait_ends() {
        use std::time::Duration;
        let busy = || io::Error::new(io::ErrorKind::WouldBlock, "cache lease held (holder pid 7)");
        let mut tries = 0;
        let taken = wait_while_held(
            || {
                tries += 1;
                if tries < 4 {
                    Err(busy())
                } else {
                    Ok(tries)
                }
            },
            Duration::from_secs(10),
            Duration::from_millis(1),
        );
        assert_eq!(taken.unwrap(), 4);
        let never: io::Result<()> = wait_while_held(
            || Err(busy()),
            Duration::from_millis(30),
            Duration::from_millis(1),
        );
        let error = never.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(error.to_string().contains("holder pid 7"), "{error}");
        let mut other = 0;
        let failed: io::Result<()> = wait_while_held(
            || {
                other += 1;
                Err(io::Error::other("disk_low"))
            },
            Duration::from_secs(10),
            Duration::from_millis(1),
        );
        assert!(failed.is_err());
        assert_eq!(other, 1);
    }
}
