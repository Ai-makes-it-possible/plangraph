//! Strict host policy and legacy lifecycle metadata. Neither ingress supplies policy paths.
use super::{decision_number, valid_item, valid_reference, Error, Scope};
use pg_worker_core::routing_log;
use serde::Deserialize;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const GRANTS: &str = "/etc/plangraph/push-grant.toml";
const MAX_CONFIG: u64 = 256 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authority {
    schema_version: u32,
    pub(super) data_repo: PathBuf,
    pub(super) remote_url: String,
    pub(crate) push_url: Option<String>,
    pub(super) project: String,
    pub(super) legacy_bindings: Vec<Binding>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    pub(super) grant_id: String,
    #[serde(rename = "ref")]
    pub(super) reference: String,
    pub(super) item: String,
    pub(super) pr: Option<u64>,
    pre_pr: Option<bool>,
}

impl Binding {
    /// The binding names the exact ref and item; the ledger supplies the owning session.
    pub(super) fn matches(&self, scope: Scope<'_>) -> bool {
        self.reference == scope.reference && self.item == scope.item
    }
}

impl Authority {
    /// Read only the fixed host policy, after verifying the file and trusted Git checkout.
    pub(crate) fn load() -> Result<Self, Error> {
        let policy = Self::parse(&host_file(Path::new(GRANTS))?)?;
        let git = policy.data_repo.join(".git");
        for path in [
            policy.data_repo.as_path(),
            &git,
            &git.join("objects"),
            &git.join("refs"),
        ] {
            trusted_dir(path)?;
        }
        trusted(&git.join("config"), false)?;
        for url in std::iter::once(policy.remote_url.as_str()).chain(policy.push_url.as_deref()) {
            if Path::new(url).is_absolute() {
                trusted_dir(Path::new(url))?;
            }
        }
        Ok(policy)
    }

    /// Decode and validate all host bindings before selecting any one of them.
    pub(crate) fn parse(text: &str) -> Result<Self, Error> {
        let policy: Self = toml::from_str(text).map_err(|_| Error::Unavailable)?;
        let mut ids = std::collections::HashSet::new();
        let valid = policy.schema_version == 1
            && policy.data_repo.is_absolute()
            && routing_log::allowed_url(&policy.remote_url)
            && policy
                .push_url
                .as_deref()
                .is_none_or(routing_log::allowed_url)
            && valid_item(&format!("{}:ITEM", policy.project))
            && policy.legacy_bindings.iter().all(|binding| {
                decision_number(&binding.grant_id).is_some()
                    && ids.insert(&binding.grant_id)
                    && valid_reference(&binding.reference)
                    && valid_item(&binding.item)
                    && binding
                        .item
                        .split_once(':')
                        .is_some_and(|(project, _)| project == policy.project)
                    && matches!(
                        (binding.pr, binding.pre_pr),
                        (Some(1..), None) | (None, Some(true))
                    )
            });
        drop(ids);
        valid.then_some(policy).ok_or(Error::Unavailable)
    }
}

/// Read a bounded regular host file through the same ownership checks for both policies.
pub(crate) fn host_file(path: &Path) -> Result<String, Error> {
    trusted_dir(path.parent().ok_or(Error::Unavailable)?)?;
    trusted(path, false)?;
    let mut text = String::new();
    fs::File::open(path)
        .map_err(|_| Error::Unavailable)?
        .take(MAX_CONFIG + 1)
        .read_to_string(&mut text)
        .map_err(|_| Error::Unavailable)?;
    (text.len() as u64 <= MAX_CONFIG)
        .then_some(text)
        .ok_or(Error::Unavailable)
}

/// Require an absolute directory chain with no symlinks or agent-writable ancestors.
fn trusted_dir(path: &Path) -> Result<(), Error> {
    if !path.is_absolute() || path.canonicalize().ok().as_deref() != Some(path) {
        return Err(Error::Unavailable);
    }
    path.ancestors().try_for_each(|entry| trusted(entry, true))
}

/// Only a root-owned regular file or directory without group or world write is authoritative.
#[cfg(unix)]
fn trusted(path: &Path, directory: bool) -> Result<(), Error> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path).map_err(|_| Error::Unavailable)?;
    let right_type = if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    };
    if !right_type || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
        return Err(Error::Unavailable);
    }
    Ok(())
}

/// Hosts without Unix ownership checks cannot open rule 3.55 authority.
#[cfg(not(unix))]
fn trusted(_: &Path, _: bool) -> Result<(), Error> {
    Err(Error::Unavailable)
}
