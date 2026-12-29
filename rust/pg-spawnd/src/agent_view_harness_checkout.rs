//! Resolve checkout facts locally and prefer recorded roles over branch inference.
use crate::agent_view_processes::read_text;
use pg_worker_core::{
    host_command, lane_repo,
    resource_history::harness::{repository_tag, session_tag, writer_role, Session},
    run::record::valid_item_key,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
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
    Some((root, head_branch(&git)?))
}

/// A detached HEAD has no checkout branch.
fn head_branch(git: &Path) -> Option<String> {
    let head = text(&git.join("HEAD"), 4096)?;
    Some(head.trim().strip_prefix("ref: refs/heads/")?.to_owned())
}

/// Recognize the operator's batch writer branch convention.
pub(crate) fn writer_branch(branch: &str) -> bool {
    branch
        .strip_prefix("codex/batch-")
        .is_some_and(|name| !name.is_empty())
}

/// Resolve the effective fetch origin through Git, within the checkout scan's budget.
fn repository(root: &Path, until: Instant) -> Option<String> {
    let mut command = Command::new("git");
    host_command::isolate_git(&mut command);
    command
        .current_dir(root)
        .args(["remote", "get-url", "origin"]);
    let output =
        host_command::output_before(&mut command, Duration::from_millis(80), Some(until)).ok()?;
    let identity = lane_repo::parse(std::str::from_utf8(&output).ok()?)?;
    if identity.host.is_empty() {
        return None;
    }
    repository_tag(&identity.host, &identity.path)
}

/// Bind branch and item once, including the absence of a batch branch.
pub(super) fn identify(cwd: &Path, summary: &mut Session) {
    let Some((root, git)) = git_dir(cwd) else {
        return;
    };
    if let Some(branch) = head_branch(&git).filter(|branch| writer_branch(branch)) {
        summary.branch = Some(branch);
        summary.role = Some("implement".into());
        summary.item = brief_item(root);
    }
}

/// Read the qualified assignment shared by the live process and transcript collectors.
pub(crate) fn brief_item(root: &Path) -> Option<String> {
    let brief = text(&root.join("BRIEF.md"), 256 * 1024)?;
    let mut keys = pg_worker_core::test_postgres::brief_keys(&brief);
    if keys.len() == 1 {
        keys.pop()
    } else {
        None
    }
}

/// Retry an unresolved origin at most once per checkout in this collection pass.
pub(super) fn resolve(
    cwd: &Path,
    repositories: &mut BTreeMap<PathBuf, Option<String>>,
    until: Instant,
) -> Option<String> {
    let (root, _) = git_dir(cwd)?;
    repositories
        .entry(root.into())
        .or_insert_with(|| repository(root, until))
        .clone()
}

#[derive(Default)]
pub(crate) struct Roles(BTreeMap<String, (String, Option<String>)>);

impl Roles {
    /// Whether a run can still attribute this otherwise unoffered session.
    pub(super) fn has(&self, id: &str) -> bool {
        self.0.contains_key(id)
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
        let item = run["item_key"].as_str().filter(|key| valid_item_key(key));
        self.0
            .entry(session_tag(id))
            .and_modify(|(chosen, key)| {
                if chosen != role {
                    *chosen = if writer_role(chosen) && writer_role(role) {
                        "writer"
                    } else {
                        "unknown"
                    }
                    .into();
                }
                if key.as_deref() != item {
                    *key = None;
                }
            })
            .or_insert_with(|| (role.into(), item.map(str::to_owned)));
    }

    /// Apply recorded role and item; two writer roles still prove a writer.
    pub(super) fn apply(&self, row: &mut Session) {
        if let Some((role, item)) = self.0.get(&row.id) {
            row.role = Some(role.clone());
            row.item.clone_from(item);
        }
    }
}
