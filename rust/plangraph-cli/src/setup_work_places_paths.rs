//! Work-place checks using the Cargo, cleanup and worktree placement readers.
use super::consumers::{check_release_target, Consumer, HostPlaces, NATIVE, RELEASE};
#[path = "setup_work_places_mounted.rs"]
mod mounted;
use mounted::{check_build, check_mounted_primary};
use pg_worker_core::{
    automatic_reap::{overlaps_hand_writer_root, validate_hand_writer_root},
    cargo_build_target::{self, MountProbe},
    cargo_cache::{shared_target_from, under_roots},
    cargo_pool,
    host_profile::Selection,
    writer_start,
};
use std::{
    env,
    ffi::OsStr,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// Check resolved Cargo or cleanup paths, including forbidden subdirectories of output roots.
pub(super) fn check_boundary(
    path: &Path,
    blocked: &[PathBuf],
    outputs: bool,
) -> Result<(), &'static str> {
    if blocked.iter().any(|base| {
        path.starts_with(base)
            || under_roots(path, &[base])
            || (outputs && (base.starts_with(path) || under_roots(base, &[path])))
    }) {
        return Err("must-not-grow");
    }
    Ok(())
}

/// Check the literal root contract used by cleanup and its managed-worktree exclusion.
pub(super) fn cleaner_directory(path: &Path, managed: &[PathBuf]) -> Result<(), &'static str> {
    validate_hand_writer_root(path).map_err(|_| "invalid-cleaner-root")?;
    if overlaps_hand_writer_root(path, managed)
        || managed
            .iter()
            .any(|root| under_roots(path, &[root]) || under_roots(root, &[path]))
    {
        return Err("managed-worktree-overlap");
    }
    Ok(())
}

/// Read the cleaner's colon-separated list, where an empty assignment disables scanning.
pub(super) fn cleaner_roots(value: Option<&OsStr>) -> impl Iterator<Item = PathBuf> + '_ {
    value
        .filter(|value| !value.is_empty())
        .into_iter()
        .flat_map(env::split_paths)
}

/// Resolve the legacy target with Cargo's expansion and relocated-cache checks.
pub(super) fn legacy_target(
    home: &Path,
    value: Option<&OsStr>,
    blocked: &[PathBuf],
) -> Result<PathBuf, &'static str> {
    // A relative override depends on the future checkout, so setup cannot prove its location.
    let primary = shared_target_from(value, home, Path::new(""))
        .map_err(|_| "build-placement-unavailable")?;
    if !primary.is_absolute() {
        return Err("checkout-relative-build-target");
    }
    if value.is_some() && !primary.is_dir() {
        return Err("missing-directory");
    }
    cargo_build_target::native_directory(&primary).map_err(|_| "build-placement-unavailable")?;
    let placement = cargo_build_target::resolve_with(
        None,
        None,
        None,
        || Ok(primary),
        &writer_start::system_probe(),
    )
    .map_err(|_| "build-placement-unavailable")?;
    check_output(
        &placement.primary,
        blocked,
        &[],
        &writer_start::system_probe(),
    )?;
    Ok(placement.primary)
}

/// Check both of the output roots used by Cargo placement.
pub(super) fn check_output(
    primary: &Path,
    blocked: &[PathBuf],
    cleaners: &[&Path],
    probe: &impl MountProbe,
) -> Result<(), &'static str> {
    let pool = cargo_pool::pool_root(primary).map_err(|_| "build-placement-unavailable")?;
    let mounts = probe
        .mount_points()
        .map_err(|_| "build-mounts-unavailable")?;
    for path in [primary, pool.as_path()] {
        check_boundary(path, blocked, true)?;
        if under_roots(path, cleaners) {
            return Err("cargo-inside-writer-root");
        }
        if mounts
            .iter()
            .any(|mount| mount != path && under_roots(mount, &[path]))
        {
            return Err("nested-cargo-mount");
        }
    }
    Ok(())
}

pub(super) struct BuildLayout<'a> {
    pub site: &'a Path,
    pub default: Option<&'a str>,
    pub blocked: &'a [PathBuf],
    pub cleaners: &'a [&'a Path],
}

/// Validate the build layouts that a consumer's selection rule can use.
pub(super) fn check_consumer(
    home: &Path,
    consumer: &Consumer,
    host: &HostPlaces,
    layout: &BuildLayout<'_>,
    probe: &impl MountProbe,
) -> Result<(), &'static str> {
    if consumer.name == NATIVE && host.build_mounts.is_none() {
        return Err("missing-build-drives");
    }
    let mounted = host.build_mounts.is_some() || host.requires_mounts;
    if mounted {
        check_build(
            layout,
            host.build_mounts.as_deref(),
            host.selection,
            consumer.name != RELEASE,
            probe,
            |primary, first_writable| match consumer.name {
                NATIVE => {
                    check_mounted_primary(primary)?;
                    check_native_pool(primary)
                }
                RELEASE => {
                    check_mounted_primary(primary)?;
                    // Ordered selection prefers the first writable mount when it has headroom.
                    // The runtime rechecks the explicit target if disk pressure causes fallback.
                    if first_writable || host.selection != Selection::Ordered {
                        check_release_target(consumer, primary)?;
                    }
                    Ok(())
                }
                _ => Ok(()),
            },
        )
    } else {
        let target = consumer
            .value(super::BUILD)
            .or_else(|| layout.default.map(Into::into));
        let primary = legacy_target(home, target.as_deref(), layout.blocked)?;
        check_output(&primary, layout.blocked, layout.cleaners, probe)?;
        if consumer.name == RELEASE {
            check_release_target(consumer, &primary)?;
        }
        Ok(())
    }
}

/// Compare resolved paths even when the Cargo directories have yet to be created.
pub(super) fn same_directory(left: &Path, right: &Path) -> bool {
    under_roots(left, &[right]) && under_roots(right, &[left])
}

/// The native spawner requires a real per-run pool, even for an otherwise valid mount.
fn check_native_pool(primary: &Path) -> Result<(), &'static str> {
    cargo_pool::try_pool_slots(primary)
        .map(drop)
        .map_err(|_| "invalid-native-cargo-pool")
}

/// Verify the existing directory and lock prerequisites without creating either one.
pub(super) fn check_write_target(path: &Path, probe: &impl MountProbe) -> Result<(), &'static str> {
    let directory = path
        .ancestors()
        .skip(1)
        .find(|ancestor| ancestor.is_dir())
        .ok_or("invalid-settings-target")?;
    if !probe.writable(directory, true) {
        return Err("settings-directory-not-writable");
    }
    // This component's fixed .env target uses the atomic writer's adjacent lock.
    let lock = path.with_extension("env.plangraph-lock");
    crate::atomic::regular(&lock).map_err(|_| "invalid-settings-lock")?;
    match fs::symlink_metadata(&lock) {
        Ok(metadata) => {
            // Match the atomic writer's fd check without opening or modifying the lock.
            // SAFETY: geteuid only reads the current effective identity.
            let owner = unsafe { libc::geteuid() };
            if metadata.is_file()
                && metadata.nlink() == 1
                && metadata.uid() == owner
                && probe.writable(&lock, false)
            {
                Ok(())
            } else {
                Err("invalid-settings-lock")
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("invalid-settings-lock"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mounted::FixtureProbe;

    #[test]
    fn mounted_primary_refuses_relocation_on_a_second_verified_disk() {
        let home = tempfile::tempdir().unwrap();
        let native = home.path().join("native");
        let alternate = home.path().join("alternate");
        let primary = native.join("plangraph/cargo-target");
        let pool = cargo_pool::pool_root(&primary).unwrap();
        let relocated = alternate.join("relocated");
        for directory in [&pool, &relocated] {
            fs::create_dir_all(directory).unwrap();
        }
        std::os::unix::fs::symlink(&relocated, &primary).unwrap();
        let probe = FixtureProbe {
            mounts: vec![native.clone(), alternate],
            writable: true,
        };
        let mounts = env::join_paths([native]).unwrap();
        let layout = BuildLayout {
            site: &relocated,
            default: None,
            blocked: &[],
            cleaners: &[],
        };
        let check = |validate: fn(&Path) -> Result<(), &'static str>| {
            check_build(
                &layout,
                Some(&mounts),
                Selection::Pinned,
                true,
                &probe,
                |primary, _| validate(primary),
            )
        };
        assert_eq!(check(|_| Ok(())), Ok(()));
        assert_eq!(
            check(check_mounted_primary),
            Err("invalid-mounted-cargo-primary")
        );
    }

    /// A second valid mount can become the active destination and must be checked too.
    #[test]
    fn validates_alternate_build_mount_without_sampling() {
        let home = tempfile::tempdir().unwrap();
        let first = home.path().join("first");
        let alternate = home.path().join("alternate");
        for path in [&first, &alternate] {
            std::fs::create_dir(path).unwrap();
        }
        let mounts = env::join_paths([&first, &alternate]).unwrap();
        let probe = FixtureProbe {
            mounts: vec![first.clone(), alternate.clone()],
            writable: true,
        };
        let primary = first.join("plangraph/cargo-target");
        let layout = BuildLayout {
            site: &primary,
            default: None,
            blocked: &[],
            cleaners: &[],
        };
        let check = |layout| {
            check_build(
                layout,
                Some(&mounts),
                Selection::MostFree,
                true,
                &probe,
                |_, _| Ok(()),
            )
        };
        assert_eq!(check(&layout), Ok(()));
        let blocked = [alternate];
        assert_eq!(
            check(&BuildLayout {
                blocked: &blocked,
                ..layout
            }),
            Err("must-not-grow")
        );
    }

    /// A pinned list cannot advance to a different mount, even when it is writable.
    #[test]
    fn refuses_pinned_fallback_without_sampling() {
        let home = tempfile::tempdir().unwrap();
        let detached = home.path().join("detached");
        let mounted = home.path().join("mounted");
        fs::create_dir(&detached).unwrap();
        fs::create_dir(&mounted).unwrap();
        let mounts = env::join_paths([&detached, &mounted]).unwrap();
        let probe = FixtureProbe {
            mounts: vec![mounted.clone()],
            writable: true,
        };
        let site = mounted.join("plangraph/cargo-target");
        let layout = BuildLayout {
            site: &site,
            default: None,
            blocked: &[],
            cleaners: &[],
        };
        let check = |selection| {
            check_build(&layout, Some(&mounts), selection, true, &probe, |_, _| {
                Ok(())
            })
        };
        assert_eq!(check(Selection::Ordered), Ok(()));
        assert_eq!(check(Selection::Pinned), Err("build-placement-unavailable"));
    }

    /// Release layout can support relocations, but native slots need a real pool.
    #[test]
    fn native_pool_refuses_symlink_layout() {
        let home = tempfile::tempdir().unwrap();
        let primary = home.path().join("build");
        let pool = cargo_pool::pool_root(&primary).unwrap();
        assert_eq!(check_native_pool(&primary), Ok(()));
        fs::create_dir(&pool).unwrap();
        assert_eq!(check_native_pool(&primary), Ok(()));
        let moved = home.path().join("moved");
        fs::rename(&pool, &moved).unwrap();
        std::os::unix::fs::symlink(moved, pool).unwrap();
        assert_eq!(
            check_native_pool(&primary),
            Err("invalid-native-cargo-pool")
        );
    }

    /// An editor changing unrelated bytes during validation leaves the proposed default unchanged.
    #[test]
    fn publication_preserves_edit_with_unchanged_defaults() {
        use crate::setup::{apply_checked, Entry, Mode};
        let home = tempfile::tempdir().unwrap();
        let target = home.path().join("settings.env");
        fs::write(&target, "OPERATOR=before\n").unwrap();
        let edited = "# operator note\nOPERATOR=before\n";
        let entry = Entry {
            platforms: vec![],
            architectures: vec![],
            explicit: false,
            component: "fixture".into(),
            target: "settings.env".into(),
            format: "env".into(),
            content: "GENERATED=default\n".into(),
            artifact: None,
        };
        let result = apply_checked(home.path(), &target, &entry, Mode::Apply, |before| {
            std::thread::scope(|scope| scope.spawn(|| fs::write(&target, edited)).join().unwrap())
                .unwrap();
            let after = crate::env::parse(&fs::read_to_string(&target).unwrap()).unwrap();
            assert_eq!(&after, before);
            Ok(())
        });
        assert_eq!(fs::read_to_string(&target).unwrap(), edited);
        assert_eq!(result, Err("settings-changed".into()));
    }

    /// A dry-run must refuse an unwritable parent without creating the settings or a lock.
    #[test]
    fn preflight_refuses_unwritable_settings_parent() {
        let home = tempfile::tempdir().unwrap();
        let target = home.path().join("missing/hand-writer-reaper.env");
        let probe = FixtureProbe {
            mounts: vec![],
            writable: false,
        };
        assert_eq!(
            check_write_target(&target, &probe),
            Err("settings-directory-not-writable")
        );
        assert!(std::fs::read_dir(home.path()).unwrap().next().is_none());
    }
}
