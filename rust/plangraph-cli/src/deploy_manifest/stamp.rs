//! Release identity from one committed checkout tree.
use super::MANIFEST_PATH;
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

    /// Verify the receipt schema, release identity, binary names and digests.
    pub(crate) fn verify(&self, release: &ReleaseStamp) -> io::Result<()> {
        if self.schema != 2
            || !object_id(&self.build_head)
            || !object_id(self.activated_head())
            || self.rust_tree != release.rust_tree
            || self.binaries.is_empty()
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
        let digest = sha256_bytes(
            format!(
                "deploy-release-v1\n{rust_tree}\n{manifest_sha256}\n{}",
                exceptions.as_deref().unwrap_or("absent")
            )
            .as_bytes(),
        );
        Ok(Self {
            head,
            rust_tree,
            manifest_sha256,
            digest,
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

/// How long a caller that holds a lock or a close page waits for one Git read.
pub(crate) const GIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// One Git read under `limit`; only a successful command answers.
fn git_within(
    program: &Path,
    repo: &Path,
    args: &[&str],
    limit: std::time::Duration,
) -> io::Result<Vec<u8>> {
    let mut git = Command::new(program);
    git.arg("-C").arg(repo).args(args);
    let output = pg_worker_core::host_command::capture(&mut git, limit)?;
    if !output.status.success() {
        let failed = format!("git {}: {}", args[0], output.status);
        return Err(io::Error::other(failed));
    }
    Ok(output.stdout)
}

pub(super) fn blob_from(
    program: &Path,
    repo: &Path,
    head: &str,
    path: &str,
    limit: std::time::Duration,
) -> io::Result<Option<Vec<u8>>> {
    // An empty listing is the one answer that says the commit has no such path.
    if git_within(program, repo, &["ls-tree", head, "--", path], limit)?.is_empty() {
        return Ok(None);
    }
    let blob = format!("{head}:{path}");
    git_within(program, repo, &["cat-file", "blob", &blob], limit).map(Some)
}

/// The blob at `head:path`, `None` when the commit has no such path; any failed read is an error.
pub(crate) fn committed_blob_within(
    repo: &Path,
    head: &str,
    path: &str,
    limit: std::time::Duration,
) -> io::Result<Option<Vec<u8>>> {
    blob_from(Path::new("git"), repo, head, path, limit)
}

/// When `head` was committed, in seconds since the epoch.
pub(crate) fn commit_time_within(
    repo: &Path,
    head: &str,
    limit: std::time::Duration,
) -> io::Result<i64> {
    let args = ["log", "-1", "--format=%ct", head, "--"];
    let text = git_within(Path::new("git"), repo, &args, limit)?;
    std::str::from_utf8(&text)
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .ok_or_else(|| io::Error::other(format!("git log: no commit time for {head}")))
}
