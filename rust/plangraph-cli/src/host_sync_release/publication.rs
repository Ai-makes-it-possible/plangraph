//! Activate verified user release binaries.
use super::rollout::restore::Snapshot;
use super::{
    binary_dir, projections, publish, release_inputs_clean, unit_plan, units, ReleaseReceipt,
    ReleaseStamp,
};
use crate::deploy_manifest::{
    report,
    setup::SetupComponent,
    stamp::{committed_blob, ArtifactRecord, UnitRecords},
    Manifest, MANIFEST_PATH,
};
use crate::land::deploy_host::{RealSys, Sys};
use crate::{host_sync::unit_env::telemetry, setup::Mode, throughput::ENV_FILE};
use pg_worker_core::hosts::{HostRegistry, Os};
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
    (producer, snapshot, explicit): (Option<&ReleaseReceipt>, Option<&mut Snapshot>, &[String]),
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
        units: install_units(repo, release, host, explicit, snapshot)?,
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

/// Refresh settings only after the binaries are on disk and before arming their units.
pub(super) fn install_units(
    repo: &Path,
    release: &ReleaseStamp,
    host: &InstallHost<'_>,
    explicit: &[String],
    mut snapshot: Option<&mut Snapshot>,
) -> io::Result<UnitRecords> {
    if let Some(journal) = snapshot.as_deref_mut() {
        telemetry_settings(repo, release, host.home, Mode::Apply, Some(journal))?;
    }
    let plan = unit_plan::prepare(repo, release, host.home, explicit, host.systemd())?;
    units::install(plan, host, snapshot)
}

/// Apply the pinned setup selector and return the files a dry run would make usable.
pub(super) fn telemetry_settings(
    repo: &Path,
    release: &ReleaseStamp,
    home: &Path,
    mode: Mode,
    snapshot: Option<&mut Snapshot>,
) -> io::Result<Vec<&'static str>> {
    if !cfg!(target_os = "linux") {
        return Ok(Vec::new());
    }
    let body = committed_blob(repo, &release.head, MANIFEST_PATH)?
        .ok_or_else(|| io::Error::other("release manifest missing"))?;
    let body = std::str::from_utf8(&body).map_err(io::Error::other)?;
    let component = if mode == Mode::DryRun {
        preview_telemetry_component(body)?
    } else {
        Manifest::parse(body)
            .map_err(io::Error::other)?
            .setup_component(telemetry::COMPONENT)
            .cloned()
    };
    let Some(component) = component else {
        return Ok(Vec::new());
    };
    let config = report::config(home);
    let roles = crate::deploy_manifest::this_host_roles(&config).map_err(io::Error::other)?;
    let registry = config.join("hosts.json");
    let registry = registry
        .try_exists()?
        .then(|| HostRegistry::load(&registry))
        .transpose()
        .map_err(io::Error::other)?;
    let host = registry
        .as_ref()
        .map(|registry| registry.self_host().id.as_str());
    if !component.applies_on(Os::Linux, host, &roles) {
        return Ok(Vec::new());
    }
    let settings = telemetry::configure_before(home, mode, || {
        if let Some(snapshot) = snapshot {
            let mut paths = Vec::new();
            for name in [ENV_FILE, telemetry::WEEKLY_ENV] {
                let path = home.join(name);
                if path.is_file() {
                    paths.push(path.canonicalize()?);
                } else if !path.try_exists()? && !path.is_symlink() {
                    paths.push(path);
                }
            }
            snapshot.capture_paths(&paths).map_err(io::Error::other)?;
        }
        Ok(())
    })?;
    let mut generated = Vec::new();
    for &(name, status, _) in &settings {
        if mode == Mode::Apply {
            println!("telemetry {name} {status}");
        } else if status == "would-add" {
            match name {
                telemetry::REPO => generated.push("throughput.env"),
                "PLANGRAPH_WEEKLY_EVIDENCE_DIR" => generated.push("five-numbers.env"),
                _ => {}
            }
        }
    }
    if mode == Mode::Apply {
        telemetry::require_settings(&settings, |_, status| status == telemetry::FILE_IO_FAILURE)?;
    }
    Ok(generated)
}

/// Decode only telemetry settings when the candidate may own a newer manifest schema.
fn preview_telemetry_component(body: &str) -> io::Result<Option<SetupComponent>> {
    let manifest: toml::Value = toml::from_str(body).map_err(io::Error::other)?;
    manifest
        .get("setup_component")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .find(|row| row.get("name").and_then(toml::Value::as_str) == Some(telemetry::COMPONENT))
        .map(|row| row.clone().try_into().map_err(io::Error::other))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Telemetry preview can read its setup selector without decoding candidate-only unit fields.
    #[test]
    fn telemetry_preview_reads_the_candidate_selector() {
        let manifest = r#"
[[unit]]
candidate_only_field = true

[[setup_component]]
name = "telemetry"
selector = { platform = "linux", roles = ["keeper"] }
[setup_component.kind]
type = "telemetry"
"#;
        let component = preview_telemetry_component(manifest).unwrap().unwrap();
        assert!(component.applies_on(Os::Linux, None, &["keeper".into()].into_iter().collect()));
    }
}
