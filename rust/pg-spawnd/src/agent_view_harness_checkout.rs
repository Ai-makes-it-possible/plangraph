//! Resolve checkout facts locally and prefer recorded roles over branch inference.
use crate::agent_view_processes::read_text;
use pg_worker_core::{
    lane_repo,
    resource_history::harness::{repository_tag, session_tag, writer_role, Session},
    run::record::valid_item_key,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// Read bounded checkout metadata only when the entire file fits.
fn text(path: &Path, limit: u64) -> Option<String> {
    let bytes = read_text(path, limit + 1)?;
    (bytes.len() as u64 <= limit)
        .then(|| String::from_utf8(bytes).ok())
        .flatten()
}

/// Find the checkout's own Git directory, including for linked worktrees.
fn git_dir(folder: &Path) -> Option<(&Path, PathBuf)> {
    if !folder.is_dir() {
        return None;
    }
    let (root, marker) = folder
        .ancestors()
        .take(32)
        .map(|at| (at, at.join(".git")))
        .find(|(_, marker)| marker.exists())?;
    if marker.is_dir() {
        Some((root, marker))
    } else {
        Some((
            root,
            root.join(text(&marker, 4096)?.strip_prefix("gitdir: ")?.trim()),
        ))
    }
}

/// Walk to the checkout root and resolve a linked worktree's own HEAD.
pub(crate) fn branch(folder: &Path) -> Option<(&Path, String)> {
    let (root, git) = git_dir(folder)?;
    Some((root, head_branch(&git)??))
}

/// The outer option distinguishes unavailable HEAD from a readable detached HEAD.
fn head_branch(git: &Path) -> Option<Option<String>> {
    let head = text(&git.join("HEAD"), 4096)?;
    let value = head.trim();
    if let Some(branch) = value
        .strip_prefix("ref: refs/heads/")
        .filter(|name| !name.is_empty())
    {
        Some(Some(branch.to_owned()))
    } else if matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(None)
    } else {
        None
    }
}

/// Recognize the operator's batch writer branch convention.
pub(crate) fn writer_branch(branch: &str) -> bool {
    branch
        .strip_prefix("codex/batch-")
        .is_some_and(|name| !name.is_empty())
}

/// Read a literal origin only when bounded local configuration establishes its identity.
pub(super) fn origin(config: &str) -> Option<&str> {
    let mut section = "";
    let mut origin = None;
    for line in config
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with(['#', ';']))
    {
        // Continued values and escaped section names need a full Git config parser.
        if line.contains('\\') {
            return None;
        }
        let mut quoted = false;
        let comment = line.find(|c| {
            if c == '"' {
                quoted = !quoted;
            }
            !quoted && matches!(c, '#' | ';')
        });
        if quoted {
            return None;
        }
        let line = comment.map_or(line, |at| &line[..at]).trim_end();
        if line.starts_with('[') {
            section = line.strip_prefix('[')?.strip_suffix(']')?.trim();
            let family = section.split([' ', '\t', '.']).next()?;
            if ["include", "includeif", "url"]
                .iter()
                .any(|name| family.eq_ignore_ascii_case(name))
            {
                return None;
            }
        } else if is_origin(section) {
            let (key, url) = line.split_once('=').unwrap_or((line, ""));
            if !key.trim().eq_ignore_ascii_case("url") {
                continue;
            }
            let url = url.trim();
            let url = url
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(url);
            if url.is_empty() || url.contains(['"', ' ', '\t']) || origin.replace(url).is_some() {
                return None;
            }
        }
    }
    origin
}

/// Git treats section names case-insensitively and quoted subsections case-sensitively.
fn is_origin(section: &str) -> bool {
    section
        .split_once([' ', '\t'])
        .is_some_and(|(family, name)| {
            family.eq_ignore_ascii_case("remote") && name.trim() == "\"origin\""
        })
        || section.eq_ignore_ascii_case("remote.origin")
}

/// Name the hosted repository of a checkout from its files, also for a linked worktree.
fn repository(git: &Path) -> Option<String> {
    let common = text(&git.join("commondir"), 4096)
        .map_or_else(|| git.to_owned(), |common| git.join(common.trim()));
    // A worktree-specific config can override or rewrite the common origin.
    if !git
        .join("config.worktree")
        .symlink_metadata()
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        return None;
    }
    let config = text(&common.join("config"), 256 * 1024)?;
    let identity = lane_repo::parse(origin(&config)?)?;
    if identity.host.is_empty() {
        return None;
    }
    repository_tag(&identity.host, &identity.path)
}

/// Retry unavailable checkout facts and prefer the branch captured by the harness.
pub(super) fn identify(cwd: &Path, summary: &mut Session, recorded: Option<&str>) -> bool {
    let Some((root, git)) = git_dir(cwd) else {
        return false;
    };
    let Some(branch) = head_branch(&git) else {
        return false;
    };
    if recorded.is_none() {
        summary.branch = branch.as_deref().and_then(batch_branch);
    }
    if summary.branch.is_some()
        && (recorded.is_none() || branch.as_deref().map(session_tag).as_deref() == recorded)
    {
        summary.item = brief_keys(root).into_iter().next();
    }
    true
}

/// Keep only bounded batch branch names in private and wire summaries.
pub(super) fn batch_branch(branch: &str) -> Option<String> {
    (branch.len() <= 172
        && writer_branch(branch)
        && branch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b)))
    .then(|| branch.into())
}

/// Read the qualified assignment shared by the live process and transcript collectors.
pub(crate) fn brief_item(root: &Path) -> Option<String> {
    let mut keys = brief_keys(root);
    (keys.len() == 1).then(|| keys.pop()).flatten()
}

/// Read the same qualified keys for both single-item and batch writer checkouts.
fn brief_keys(root: &Path) -> Vec<String> {
    text(&root.join("BRIEF.md"), 256 * 1024).map_or_else(Vec::new, |brief| {
        pg_worker_core::test_postgres::brief_keys(&brief)
    })
}

/// Retry an unresolved origin at most once per checkout in this collection pass.
pub(super) fn resolve(
    cwd: &Path,
    repositories: &mut BTreeMap<PathBuf, Option<String>>,
) -> Option<String> {
    let (root, git) = git_dir(cwd)?;
    repositories
        .entry(root.into())
        .or_insert_with(|| repository(&git))
        .clone()
}

#[derive(Default)]
pub(crate) struct Roles {
    records: BTreeMap<String, RoleEvidence>,
    incomplete: bool,
}

#[derive(Default)]
struct RoleEvidence {
    role: String,
    at: Option<i64>,
    item: Option<String>,
    writer_seen: bool,
}

impl Roles {
    /// A missing directory has no role records. A failed read can hide a recorded role.
    pub(crate) fn limit_inference(&mut self, state: &Path, failed: &Value) {
        self.incomplete = failed.as_array().into_iter().flatten().any(|failure| {
            let Some(source @ ("runs" | "sessions")) = failure["source"].as_str() else {
                return false;
            };
            failure["reason"] != "missing" || state.join(source).is_dir()
        });
    }

    /// Whether unread role records can make branch attribution ambiguous.
    pub(super) fn incomplete(&self) -> bool {
        self.incomplete
    }

    /// Record session evidence as the agent inventory reads each run.
    pub(crate) fn observe(&mut self, run: &Value) {
        let Some(id) = run["session_id"]
            .as_str()
            .or_else(|| run["sessionId"].as_str())
        else {
            return;
        };
        let Some(role) = run["role"].as_str() else {
            return;
        };
        let item = run["item_key"]
            .as_str()
            .into_iter()
            .chain(
                run["item_keys"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            )
            .find(|key| valid_item_key(key));
        let at = ["started", "launched_ts"].into_iter().find_map(|key| {
            run[key]
                .as_f64()
                .filter(|at| *at >= 0.0)
                .map(|at| (at * 1000.0) as i64)
        });
        let current = self.records.entry(session_tag(id)).or_default();
        current.writer_seen |= writer_role(role);
        if current.role.is_empty()
            || (at, role, item) > (current.at, current.role.as_str(), current.item.as_deref())
        {
            current.role = role.into();
            current.at = at;
            current.item = item.map(str::to_owned);
        }
    }

    /// Recorded evidence outranks branch inference and preserves any earlier writer role.
    pub(crate) fn apply(&self, row: &mut Session) {
        if let Some(evidence) = self.records.get(&row.id) {
            row.role = Some(evidence.role.clone());
            row.role_at = Some(evidence.at.unwrap_or_default());
            row.writer_seen = evidence.writer_seen;
            if evidence.item.is_some() {
                row.item.clone_from(&evidence.item);
            }
        } else if self.incomplete {
            row.branch = None;
        } else if row.branch.is_some() {
            row.role = Some("implement".into());
        }
    }
}
