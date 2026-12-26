//! Activate verified user release binaries.
use super::{
    binary_dir, projections, publish, release_inputs_clean, unit_plan, units, ReleaseReceipt,
    ReleaseStamp,
};
use crate::deploy_manifest::stamp::ArtifactRecord;
use crate::land::deploy_host::{RealSys, Sys};
use std::{collections::BTreeMap, fs, io, io::Write, path::Path};

pub(super) struct InstallHost<'a> {
    pub(super) home: &'a Path,
    pub(super) name: &'a str,
    #[cfg(target_os = "linux")]
    pub(super) sys: &'a dyn Sys,
}

impl<'a> InstallHost<'a> {
    /// Use the same user manager for preflight and release publication.
    pub(super) fn systemd(&self) -> &dyn Sys {
        #[cfg(target_os = "linux")]
        {
            self.sys
        }
        #[cfg(not(target_os = "linux"))]
        {
            &RealSys
        }
    }

    /// Use the local host's commands with the caller's rollout identity.
    pub(super) fn local(home: &'a Path, name: &'a str) -> Self {
        Self {
            home,
            name,
            #[cfg(target_os = "linux")]
            sys: &RealSys,
        }
    }
}

/// Mark binary-only activation under the install lock before any release files change.
pub(super) fn activate_locked<T>(
    state: &Path,
    direct: bool,
    install: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    use pg_worker_core::admission::release::{begin_direct_activation, finish_direct_activation};
    if !direct {
        let installed = install()?;
        finish_direct_activation(state, true)?;
        return Ok(installed);
    }
    begin_direct_activation(state)?;
    let result = install();
    let finish = finish_direct_activation(state, result.is_ok());
    match (result, finish) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(marker)) => Err(io::Error::other(format!(
            "{error}; placement activation receipt: {marker}"
        ))),
    }
}

/// Publish both newly compiled and transferred binaries under the same receipt contract.
pub(super) fn publish_release(
    repo: &Path,
    host: &InstallHost<'_>,
    stamp: &Path,
    release: &ReleaseStamp,
    artifacts: &Path,
    names: &[String],
    (producer, snapshot, unit_plan): (
        Option<&ReleaseReceipt>,
        Option<&mut super::rollout::restore::Snapshot>,
        unit_plan::Plan,
    ),
) -> io::Result<()> {
    projections::refresh(host.home)?;
    let bin = binary_dir(host.home);
    fs::create_dir_all(&bin)?;
    let mut digests = BTreeMap::new();
    for name in names {
        let out = bin.join(name);
        let expected = producer.map(|receipt| receipt.binaries[name].sha256.as_str());
        let digest = publish(&artifacts.join(name), &out, expected)?;
        digests.insert(
            name.clone(),
            ArtifactRecord {
                sha256: digest,
                release_stamp: release.digest.clone(),
            },
        );
        println!("RELEASE INSTALLED {}", out.display());
    }
    if ReleaseStamp::from_repo(repo)? != *release || !release_inputs_clean(repo)? {
        return Err(io::Error::other(
            "checkout release inputs changed during publication",
        ));
    }
    let receipt = ReleaseReceipt {
        schema: 2,
        build_head: producer.map_or_else(
            || release.head.clone(),
            |receipt| receipt.build_head.clone(),
        ),
        activated_head: Some(release.head.clone()),
        rust_tree: release.rust_tree.clone(),
        binaries: digests,
        units: units::install(unit_plan, host, snapshot)?,
    };
    if ReleaseStamp::from_repo(repo)? != *release {
        return Err(io::Error::other("checkout changed during unit publication"));
    }
    receipt.save(stamp)?;
    let dir = stamp
        .parent()
        .ok_or_else(|| io::Error::other("release stamp has no directory"))?;
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    writeln!(staged, "{}", release.rust_tree)?;
    staged.as_file().sync_all()?;
    staged.persist(stamp).map_err(|err| err.error)?;
    Ok(())
}
