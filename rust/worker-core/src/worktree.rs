//! One git worktree per attempt, on branch `attempt/<card>/<n>`.

use crate::git::{check_rev, git, GitError};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub mod detached;
pub use detached::{refresh_persistent, Detached};

const PREFIX: &str = "attempt/";

/// Identity of an attempt: a card and a 1-based attempt number.
///
/// `segment` is only set on ids parsed back from a branch name, where the card
/// is no longer known (the segment carries a one-way hash). Identity (`Eq`,
/// `Hash`, `Ord`) is the segment plus the number, so a parsed id equals the id
/// that produced the branch.
#[derive(Debug, Clone)]
pub struct AttemptId {
    pub card: String,
    pub n: u32,
    segment: Option<String>,
}

impl AttemptId {
    fn segment(&self) -> String {
        self.segment
            .clone()
            .unwrap_or_else(|| safe_segment(&self.card))
    }
}

impl PartialEq for AttemptId {
    fn eq(&self, o: &Self) -> bool {
        (self.n, self.segment()) == (o.n, o.segment())
    }
}
impl Eq for AttemptId {}
impl std::hash::Hash for AttemptId {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        (self.segment(), self.n).hash(h);
    }
}
impl PartialOrd for AttemptId {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for AttemptId {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (self.segment(), self.n).cmp(&(o.segment(), o.n))
    }
}

impl AttemptId {
    /// True when this attempt belongs to `card` (ids parsed from a branch keep only the hash-bearing segment, so compare segments).
    pub fn is_card(&self, card: &str) -> bool {
        self.segment() == safe_segment(card)
    }
    pub fn new(card: impl Into<String>, n: u32) -> Self {
        AttemptId {
            card: card.into(),
            n,
            segment: None,
        }
    }

    /// The branch `attempt/<segment>/<n>`; `<segment>` is [`safe_segment`] of
    /// the card, so a hostile key cannot reach outside `attempt/`.
    pub fn branch(&self) -> String {
        format!("{PREFIX}{}/{}", self.segment(), self.n)
    }

    /// The directory name of this attempt's worktree under the workroot:
    /// `<segment>-<n>`. The one place that name is built.
    pub fn dir_name(&self) -> String {
        format!("{}-{}", self.segment(), self.n)
    }

    /// Parse a short branch name (`attempt/<card>/<n>`); `None` for anything else.
    pub fn parse_branch(name: &str) -> Option<AttemptId> {
        let rest = name.strip_prefix(PREFIX)?;
        let (card, n) = rest.rsplit_once('/')?;
        if card.is_empty() {
            return None;
        }
        Some(AttemptId {
            card: card.to_string(),
            n: n.parse().ok()?,
            segment: Some(card.to_string()),
        })
    }
}

/// Longest readable part of a segment (a `-<hash>` of [`HASH_LEN`] hex digits
/// always follows).
const SEGMENT_MAX: usize = 48;

/// Hex digits of the 64-bit key hash appended to every segment (the whole
/// FNV-1a 64 value, so accidental collisions between distinct keys are out of reach).
const HASH_LEN: usize = 16;

/// `key` as one safe path/ref segment: non-empty, only `[A-Za-z0-9_-]`, no
/// `..`, no leading `-` or `.`, no trailing `.` or `.lock`. The readable part is
/// the key with every other character rewritten, and a stable 64-bit hash of the
/// ORIGINAL key is ALWAYS appended, even when nothing was rewritten. That makes
/// the mapping injective in practice: a key that equals another key's rewritten
/// form (`a/b` -> `a_b-<h>`, literal `a_b-<h>`) still gets its own suffix, so two
/// distinct keys never share a worktree or branch. NOT idempotent by design;
/// ids parsed from a branch keep their segment verbatim instead.
pub fn safe_segment(key: &str) -> String {
    let mut clean: String = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(SEGMENT_MAX)
        .collect();
    if clean.is_empty() || clean.starts_with('-') {
        clean.insert(0, '_');
    }
    format!(
        "{clean}-{}",
        &crate::hash::hash_bytes(key.as_bytes())[..HASH_LEN]
    )
}

impl fmt::Display for AttemptId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.card, self.n)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptWorktree {
    pub id: AttemptId,
    pub path: PathBuf,
    pub head: String,
}

/// Serialize worktree registration and quarantine moves in the common Git directory.
pub fn mutation_lock(repo: &Path) -> Result<crate::lockfile::LockGuard, GitError> {
    let common = git(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let path = Path::new(&common).join("plangraph-worktree.lock");
    crate::lockfile::lock_with_retry(&path, std::time::Duration::from_secs(5), &mut rand::rng())
        .map_err(|e| std::io::Error::other(e).into())
}

/// Locate the shared receipt for an exact-head fast check across linked worktrees.
pub fn fast_check_stamp(repo: &Path, head: &str) -> Result<PathBuf, GitError> {
    if !matches!(head.len(), 40 | 64) || !head.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(GitError::BadRev(head.to_owned()));
    }
    Ok(fast_check_state_dir(repo)?.join(head))
}

/// Locate the shared directory for fast-check receipts and disposable worktrees.
pub fn fast_check_state_dir(repo: &Path) -> Result<PathBuf, GitError> {
    Ok(repository_state_dir(repo)?.join("fast-checks"))
}

/// Resolve the shared state owned by this repository's Git administration directory.
pub(crate) fn repository_state_dir(repo: &Path) -> Result<PathBuf, GitError> {
    git(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map(|common| Path::new(&common).join("plangraph-state"))
}

/// Create a worktree at `dest` for `id`, on a new branch starting at `base_sha`, and arm it with
/// the managed hooks.
pub fn create(
    repo: &Path,
    base_sha: &str,
    dest: &Path,
    id: &AttemptId,
) -> Result<AttemptWorktree, GitError> {
    let registry = crate::writer_hooks::host_registry();
    create_armed(repo, base_sha, dest, id, (&registry, Command::new("cargo")))
}

/// [`create`] with the host registry and the Cargo that builds the hook installer.
pub(crate) fn create_armed(
    repo: &Path,
    base_sha: &str,
    dest: &Path,
    id: &AttemptId,
    (registry, cargo): (&Path, Command),
) -> Result<AttemptWorktree, GitError> {
    check_rev(base_sha)?;
    let creation = mutation_lock(repo)?;
    let git_dest = crate::workspace_launch::git_worktree_path(dest);
    // `--`: nothing after it can be taken for an option.
    crate::work_copies::create(
        repo,
        dest,
        crate::work_copies::Owner {
            kind: crate::work_disks::CheckoutKind::Runs,
            run_id: None,
            item_keys: std::slice::from_ref(&id.card),
        },
        || {
            git(
                repo,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    &id.branch(),
                    "--",
                    &git_dest.to_string_lossy(),
                    base_sha,
                ],
            )
            .map_err(std::io::Error::other)
        },
    )?;
    drop(creation);
    let branch = id.branch();
    crate::writer_hooks::arm_added(repo, dest, (&branch, base_sha), registry, cargo)
        .map_err(std::io::Error::other)?;
    Ok(AttemptWorktree {
        id: id.clone(),
        path: dest.to_path_buf(),
        head: git(dest, &["rev-parse", "HEAD"])?,
    })
}

/// Remove a worktree (forced, discarding local changes). The branch is kept.
pub fn remove(repo: &Path, path: &Path) -> Result<(), GitError> {
    let _lock = mutation_lock(repo)?;
    crate::cleanup_policy::Policy::load()?.check(path, Some(repo))?;
    disk::remove_legacy_target(path)?;
    crate::work_copies::remove(path, || {
        crate::cleanup_policy::remove(path, Some(repo), None, "attempt-worktree", || {
            git(
                repo,
                &[
                    "worktree",
                    "remove",
                    "--force",
                    "--",
                    &crate::workspace_launch::git_worktree_path(path).to_string_lossy(),
                ],
            )
            .map(drop)
            .map_err(std::io::Error::other)
        })
    })?;
    Ok(())
}

/// List worktrees whose checked-out branch is an attempt branch.
pub fn list(repo: &Path) -> Result<Vec<AttemptWorktree>, GitError> {
    let out = git(repo, &["worktree", "list", "--porcelain"])?;
    let mut res = Vec::new();
    for block in out.split("\n\n") {
        let (mut path, mut head, mut branch) = (None, String::new(), None);
        for line in block.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                path = Some(PathBuf::from(p));
            } else if let Some(h) = line.strip_prefix("HEAD ") {
                head = h.to_string();
            } else if let Some(b) = line.strip_prefix("branch refs/heads/") {
                branch = Some(b.to_string());
            }
        }
        if let (Some(path), Some(b)) = (path, branch) {
            if let Some(id) = AttemptId::parse_branch(&b) {
                res.push(AttemptWorktree { id, path, head });
            }
        }
    }
    Ok(res)
}

#[cfg(test)]
#[path = "worktree_tests.rs"]
mod tests;

#[path = "worktree_disk.rs"]
pub(crate) mod disk;
