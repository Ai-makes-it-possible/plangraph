//! Release identity from one committed checkout tree.
use super::MANIFEST_PATH;
use crate::keeper_state_artifact::{self, Artifact};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::process::Command;

pub const EXCEPTIONS_PATH: &str = "deploy/exceptions.toml";
pub use crate::runner::download::sha256_file;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseStamp {
    pub head: String,
    pub rust_tree: String,
    pub manifest_sha256: String,
    pub digest: String,
    pub(crate) keeper_package: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactRecord {
    pub sha256: String,
    pub release_stamp: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReleaseReceipt {
    pub schema: u8,
    pub build_head: String,
    #[serde(default)]
    pub activated_head: Option<String>,
    pub rust_tree: String,
    pub binaries: BTreeMap<String, ArtifactRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keeper_state: Option<Artifact>,
    #[serde(default)]
    pub units: UnitRecords,
}

pub(crate) type UnitRecords = BTreeMap<String, BTreeMap<String, UnitRecord>>;

/// The release install's disposition for one manifest member or explicit unit copy.
#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UnitRecord {
    pub installed: bool,
    pub enabled: bool,
    pub skipped: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explicit_copy_requested: bool,
}

impl UnitRecord {
    /// Report a managed file whose activation was skipped.
    pub(crate) fn installed(reason: &str) -> Self {
        Self {
            installed: true,
            ..Self::skipped(reason)
        }
    }

    /// Report a manifest member left to its role, operator or separate installer.
    pub(crate) fn skipped(reason: &str) -> Self {
        Self {
            installed: false,
            enabled: false,
            skipped: Some(reason.into()),
            explicit_copy_requested: false,
        }
    }

    /// Update the observed disposition while retaining the explicit copy request.
    pub(crate) fn observe(&mut self, observed: Self) {
        *self = Self {
            explicit_copy_requested: self.explicit_copy_requested,
            ..observed
        };
    }
}

impl ReleaseReceipt {
    /// The last host-sync activation, or the installed build for receipts predating activation tracking.
    pub(crate) fn activated_head(&self) -> &str {
        self.activated_head.as_deref().unwrap_or(&self.build_head)
    }

    /// Atomically record the verified installation or an activation using its existing binaries.
    pub(crate) fn save(&self, stamp: &Path) -> io::Result<()> {
        pg_worker_core::run::record_io::atomic_write_private(
            &stamp.with_extension("json"),
            &serde_json::to_vec(self)?,
        )
    }

    /// Load a receipt whose artifacts match the expected release inputs.
    pub(crate) fn load(path: &Path, release: &ReleaseStamp) -> io::Result<Self> {
        let receipt = Self::read(path)?;
        receipt.verify(release)?;
        Ok(receipt)
    }

    /// Read a host's receipt before choosing the revision to verify.
    pub(crate) fn read(path: &Path) -> io::Result<Self> {
        let bytes = std::fs::read(path.with_extension("json"))?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// Verify the receipt schema, release identity and artifact metadata.
    pub(crate) fn verify(&self, release: &ReleaseStamp) -> io::Result<()> {
        if self.schema != 2
            || !object_id(&self.build_head)
            || !object_id(self.activated_head())
            || self.rust_tree != release.rust_tree
            || self.binaries.is_empty()
            || self.keeper_state.is_some() != release.keeper_package.is_some()
            || self.keeper_state.as_ref().is_some_and(|artifact| {
                !artifact.compatible() || artifact.release_stamp != release.digest
            })
            || self.binaries.iter().any(|(name, artifact)| {
                name.is_empty()
                    || matches!(name.as_str(), "." | "..")
                    || !name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
                    || !crate::runner::download::valid_hash(&artifact.sha256)
                    || artifact.release_stamp != release.digest
            })
        {
            return Err(io::Error::other(
                "release receipt differs from the pinned release or is invalid",
            ));
        }
        Ok(())
    }
}

impl ReleaseStamp {
    /// Pin the committed Rust tree and deployment inputs from a single revision.
    pub fn from_repo(repo: &Path) -> io::Result<Self> {
        Self::from_revision(repo, "HEAD")
    }

    /// Pin the inputs of the requested release revision, including from a train checkout.
    pub(crate) fn from_revision(repo: &Path, revision: &str) -> io::Result<Self> {
        let head = git(
            repo,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{revision}^{{commit}}"),
            ],
        )?;
        if !object_id(&head) {
            return Err(io::Error::other("unrecognized checkout revision"));
        }
        let (_, _, rust_tree) = tree_entry(repo, &head, "rust")?
            .filter(|(mode, kind, _)| mode == "040000" && kind == "tree")
            .ok_or_else(|| io::Error::other("checkout has no Rust tree"))?;
        let manifest_sha256 = blob_hash(repo, &head, MANIFEST_PATH)?
            .ok_or_else(|| io::Error::other(format!("checkout is missing {MANIFEST_PATH}")))?;
        let exceptions = blob_hash(repo, &head, EXCEPTIONS_PATH)?;
        let keeper_package =
            if tree_entry(repo, &head, keeper_state_artifact::CRATE_PATH)?.is_some() {
                let (_, _, source) = tree_entry(repo, &head, "src/plangraph")?
                    .filter(|(_, kind, _)| kind == "tree")
                    .ok_or_else(|| {
                        io::Error::other("Keeper extension release has no Python package")
                    })?;
                Some(source)
            } else {
                None
            };
        let mut inputs = format!(
            "deploy-release-v1\n{rust_tree}\n{manifest_sha256}\n{}",
            exceptions.as_deref().unwrap_or("absent")
        );
        if let Some(source) = &keeper_package {
            inputs.push_str(&format!("\nkeeper-state-abi3-311\n{source}"));
        }
        let digest = sha256_bytes(inputs.as_bytes());
        Ok(Self {
            head,
            rust_tree,
            manifest_sha256,
            digest,
            keeper_package,
        })
    }
}

pub(crate) fn sha256_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn object_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(crate) fn git(repo: &Path, args: &[&str]) -> io::Result<String> {
    Ok(String::from_utf8_lossy(&git_bytes(repo, args)?)
        .trim()
        .into())
}

fn git_bytes(repo: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let mut command = Command::new("git");
    pg_worker_core::host_command::isolate_git(&mut command);
    let output = command.current_dir(repo).args(args).output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

fn tree_entry(repo: &Path, head: &str, path: &str) -> io::Result<Option<(String, String, String)>> {
    let bytes = git_bytes(repo, &["ls-tree", "-z", head, "--", path])?;
    if bytes.is_empty() {
        return Ok(None);
    }
    let entry = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|row| row.strip_suffix('\0'))
        .and_then(|row| row.split_once('\t'))
        .filter(|(_, name)| *name == path)
        .and_then(|(fields, _)| {
            let mut fields = fields.split(' ');
            let (mode, kind, id) = (fields.next()?, fields.next()?, fields.next()?);
            (fields.next().is_none() && object_id(id))
                .then(|| (mode.into(), kind.into(), id.into()))
        })
        .ok_or_else(|| io::Error::other(format!("malformed tree entry for {path}")))?;
    Ok(Some(entry))
}

fn blob_hash(repo: &Path, head: &str, path: &str) -> io::Result<Option<String>> {
    committed_blob(repo, head, path).map(|bytes| bytes.map(|bytes| sha256_bytes(&bytes)))
}

pub(crate) fn committed_blob(repo: &Path, head: &str, path: &str) -> io::Result<Option<Vec<u8>>> {
    let Some((mode, kind, id)) = tree_entry(repo, head, path)? else {
        return Ok(None);
    };
    if !matches!(mode.as_str(), "100644" | "100755") || kind != "blob" {
        return Err(io::Error::other(format!(
            "{path} must be a regular Git blob"
        )));
    }
    git_bytes(repo, &["cat-file", "blob", &id]).map(Some)
}
