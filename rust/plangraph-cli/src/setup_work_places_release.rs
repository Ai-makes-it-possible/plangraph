//! Read-only classification of the rollout input that can replace local Cargo.
use crate::{
    deploy_manifest::{
        claude_hooks::SETTINGS_PATH,
        roles::resolve_host_roles,
        stamp::{committed_blob, git, object_id, ReleaseReceipt, ReleaseStamp},
        Manifest, MANIFEST_PATH,
    },
    host_sync::release::{executable, stamp_path, verify_installed},
    land::deploy_derive::Crates,
};
use serde::Deserialize;
use std::{
    fs::{File, OpenOptions},
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
pub(super) struct ReleasePolicy {
    pub repo: PathBuf,
    build_host: Option<BuildHost>,
    with_keeper_backup: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BuildHost {
    state_dir: PathBuf,
    bin_dir: PathBuf,
}

impl ReleasePolicy {
    /// Read the policy fields used for Cargo placement. The service may follow a policy symlink.
    pub(super) fn read(path: &Path) -> io::Result<Option<Self>> {
        let file = match open_regular(path) {
            Ok(file) => file,
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && path
                        .symlink_metadata()
                        .is_err_and(|error| error.kind() == io::ErrorKind::NotFound) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        if file.metadata()?.len() == 0 {
            return Ok(None);
        }
        let policy: Self = serde_json::from_reader(file)?;
        if !policy.repo.is_absolute() {
            return Err(io::Error::other("release checkout must be absolute"));
        }
        Ok(Some(policy))
    }

    /// A matching producer must supply the release binaries and hooks to replace a local build.
    pub(super) fn uses_build_host(
        &self,
        config_dir: &Path,
        roles: Option<&str>,
    ) -> io::Result<bool> {
        let Some(source) = &self.build_host else {
            return Ok(false);
        };
        if [&source.state_dir, &source.bin_dir]
            .iter()
            .any(|path| !path.is_absolute() || !path.is_dir())
        {
            return Err(io::Error::other("build host directories are unavailable"));
        }
        let keeper =
            resolve_host_roles(config_dir, roles).is_ok_and(|roles| roles.contains("keeper"));
        if keeper && self.with_keeper_backup == Some(false) {
            return Err(io::Error::other("keeper release required by host role"));
        }
        let with_keeper = keeper || self.with_keeper_backup == Some(true);
        let record = stamp_path(&source.state_dir, with_keeper).with_extension("json");
        let lock = match open_regular(&source.state_dir.join("release-install.lock")) {
            Ok(lock) => lock,
            Err(error) if error.kind() == io::ErrorKind::NotFound && !record.try_exists()? => {
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        lock.try_lock_shared().map_err(io::Error::other)?;
        let receipt: ReleaseReceipt = match open_regular(&record) {
            Ok(file) => serde_json::from_reader(file)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        if !object_id(receipt.activated_head()) {
            return Err(io::Error::other("invalid build host revision"));
        }
        // Setup observes the cached tracking ref. The rollout will check its fetched tip again.
        let Ok(head) = git(
            &self.repo,
            &["rev-parse", "--verify", "refs/remotes/origin/main"],
        ) else {
            return Ok(false);
        };
        if receipt.activated_head() != head {
            return Ok(false);
        }
        receipt.verify(&ReleaseStamp::from_revision(&self.repo, &head)?)?;
        verify_installed(&source.bin_dir, &receipt)?;
        self.check_artifacts(&head, with_keeper, &receipt)?;
        self.hooks_covered(&head, &receipt)
    }

    fn check_artifacts(
        &self,
        head: &str,
        with_keeper: bool,
        receipt: &ReleaseReceipt,
    ) -> io::Result<()> {
        let show = |path: &str| git(&self.repo, &["show", &format!("{head}:{path}")]);
        let workspace: toml::Table = show("rust/Cargo.toml")?.parse().map_err(io::Error::other)?;
        let members = workspace
            .get("workspace")
            .and_then(|workspace| workspace.get("members"))
            .and_then(toml::Value::as_array)
            .filter(|members| !members.is_empty())
            .ok_or_else(|| io::Error::other("candidate workspace members are missing"))?;
        let manifests = members
            .iter()
            .map(|member| {
                let dir = member
                    .as_str()
                    .map(|dir| dir.trim_start_matches("./").trim_end_matches('/'))
                    .filter(|dir| !dir.contains(['*', '?', '[', ']', '{', '}']))
                    .ok_or_else(|| io::Error::other("invalid candidate workspace member"))?;
                let manifest = show(&format!("rust/{dir}/Cargo.toml"))?;
                manifest.parse::<toml::Table>().map_err(io::Error::other)?;
                Ok((dir.to_owned(), manifest))
            })
            .collect::<io::Result<_>>()?;
        let mut required = Crates::marks(&manifests, "host-binaries");
        if with_keeper {
            required.extend(Crates::marks(&manifests, "optional-host-binaries"));
        }
        required.extend(["plangraph", "pg-spawnd", "pg-disk-hygiene"].map(str::to_owned));
        for program in required {
            if !receipt.binaries.contains_key(&executable(&program)) {
                return Err(io::Error::other(format!(
                    "candidate receipt is missing {program}"
                )));
            }
        }
        Ok(())
    }

    fn hooks_covered(&self, head: &str, receipt: &ReleaseReceipt) -> io::Result<bool> {
        let Some(settings) = committed_blob(&self.repo, head, SETTINGS_PATH)? else {
            return Ok(true);
        };
        let manifest = committed_blob(&self.repo, head, MANIFEST_PATH)?
            .ok_or_else(|| io::Error::other("candidate manifest is missing"))?;
        let manifest =
            Manifest::parse(&String::from_utf8_lossy(&manifest)).map_err(io::Error::other)?;
        let hooks = manifest
            .claude_hook_binaries(&String::from_utf8_lossy(&settings))
            .map_err(io::Error::other)?;
        Ok(hooks
            .values()
            .all(|(_, name)| receipt.binaries.contains_key(&executable(name))))
    }
}

fn open_regular(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular release file"));
    }
    Ok(file)
}
