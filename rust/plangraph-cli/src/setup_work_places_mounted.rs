//! Check configured Cargo mounts without starting an admission or creating output directories.
use super::{check_boundary, check_output, same_directory, BuildLayout};
use pg_worker_core::{cargo_build_target::MountProbe, host_profile::Selection, work_disks};
use std::{env, ffi::OsStr, io, path::Path};

/// Native and release mount leases open the primary without following symlinks.
pub(super) fn check_mounted_primary(primary: &Path) -> Result<(), &'static str> {
    match primary.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err("invalid-mounted-cargo-primary"),
    }
}

/// Verify possible build candidates without sampling capacity or admitting a run.
pub(super) fn check_build(
    layout: &BuildLayout<'_>,
    mounts: Option<&OsStr>,
    selection: Selection,
    requires_site_target: bool,
    probe: &impl MountProbe,
    validate: impl Fn(&Path, bool) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let pinned = if selection == Selection::Pinned {
        Some(
            mounts
                .and_then(|value| env::split_paths(value).next())
                .ok_or("build-placement-unavailable")?,
        )
    } else {
        None
    };
    let (roots, _) = work_disks::build_inventory_with(mounts, probe);
    let mut matches_site = !requires_site_target;
    let mut usable = false;
    for root in roots.into_iter().filter(|root| {
        root.writable
            && pinned
                .as_ref()
                .is_none_or(|mount| mount.as_os_str() == root.mount.as_os_str())
    }) {
        check_boundary(&root.mount, layout.blocked, false)?;
        check_output(&root.primary, layout.blocked, layout.cleaners, probe)?;
        validate(&root.primary, !usable)?;
        usable = true;
        matches_site = matches_site || same_directory(&root.primary, layout.site);
    }
    if !usable {
        return Err("build-placement-unavailable");
    }
    if !matches_site {
        return Err("effective-build-root-differs");
    }
    Ok(())
}

#[cfg(test)]
pub(super) struct FixtureProbe {
    pub(super) mounts: Vec<std::path::PathBuf>,
    pub(super) writable: bool,
}

#[cfg(test)]
impl MountProbe for FixtureProbe {
    fn mount_points(&self) -> io::Result<Vec<std::path::PathBuf>> {
        Ok(self.mounts.clone())
    }

    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        let device = self.mounts.iter().position(|mount| path.starts_with(mount));
        Ok((device.map_or(0, |index| index as u64 + 1), 0))
    }

    fn writable(&self, _: &Path, _: bool) -> bool {
        self.writable
    }

    fn sample(&self, _: &Path) -> io::Result<pg_worker_core::disk_runtime::DiskSpace> {
        panic!("configuration verification must not measure admission headroom")
    }
}

#[cfg(test)]
mod tests {
    use super::super::{check_consumer, RELEASE};
    use super::*;
    use pg_worker_core::{cargo_build_target, disk_runtime::DiskSpace};
    use std::fs;

    struct WithHeadroom<'a>(&'a FixtureProbe);

    impl MountProbe for WithHeadroom<'_> {
        fn mount_points(&self) -> io::Result<Vec<std::path::PathBuf>> {
            self.0.mount_points()
        }

        fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
            self.0.identity(path)
        }

        fn writable(&self, path: &Path, directory: bool) -> bool {
            self.0.writable(path, directory)
        }

        fn sample(&self, _: &Path) -> io::Result<DiskSpace> {
            Ok(DiskSpace {
                free: 80 << 30,
                total: 100 << 30,
            })
        }
    }

    #[test]
    fn ordered_release_target_matches_first_writable_mount_and_checks_alternate_outputs() {
        use super::super::super::consumers::{consumer_settings, host_places};

        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config/plangraph");
        let first = home.path().join("release-first");
        let second = home.path().join("release-second");
        let writer = home.path().join("native/plangraph/cargo-target");
        for path in [&config, &first, &second, &writer] {
            fs::create_dir_all(path).unwrap();
        }
        let layout = BuildLayout {
            site: &writer,
            default: None,
            blocked: &[],
            cleaners: &[],
        };
        let first_target = first.join("plangraph/cargo-target");
        let second_target = second.join("plangraph/cargo-target");
        let mounts = env::join_paths([&first, &second]).unwrap();
        let probe = FixtureProbe {
            mounts: vec![first.clone(), second.clone()],
            writable: true,
        };
        let actual = cargo_build_target::resolve_with_rule(
            Some(&mounts),
            None,
            None,
            Selection::Ordered,
            || panic!("ordered build has mounted targets"),
            &WithHeadroom(&probe),
        )
        .unwrap();
        assert_eq!(actual.primary, first_target);
        let check = |target: &Path, layout: &BuildLayout<'_>, probe: &FixtureProbe, policy| {
            fs::write(
                config.join("host-sync.env"),
                format!(
                    "PLANGRAPH_BUILD_MOUNTS={}\nPLANGRAPH_BUILD_DRIVE_POLICY={policy}:5:5\nCARGO_TARGET_DIR={}\n",
                    mounts.to_str().unwrap(),
                    target.display()
                ),
            )
            .unwrap();
            let release = consumer_settings(home.path(), &Default::default())
                .unwrap()
                .into_iter()
                .find(|consumer| consumer.name == RELEASE && consumer.builds)
                .unwrap();
            let host = host_places(home.path(), &release).unwrap();
            check_consumer(home.path(), &release, &host, layout, probe)
        };
        assert_eq!(check(&first_target, &layout, &probe, "ordered"), Ok(()));
        assert_eq!(check(&first_target, &layout, &probe, "pinned"), Ok(()));
        assert_eq!(
            check(&second_target, &layout, &probe, "ordered"),
            Err("release-cargo-target-differs")
        );
        let blocked = [second.clone()];
        assert_eq!(
            check(
                &first_target,
                &BuildLayout {
                    blocked: &blocked,
                    ..layout
                },
                &probe,
                "ordered"
            ),
            Err("must-not-grow")
        );
        let detached = FixtureProbe {
            mounts: vec![second],
            ..probe
        };
        assert_eq!(check(&second_target, &layout, &detached, "ordered"), Ok(()));
        assert_eq!(
            check(&second_target, &layout, &detached, "pinned"),
            Err("build-placement-unavailable")
        );
    }
}
