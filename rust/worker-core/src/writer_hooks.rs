//! One rule for a writer clone's Git hooks: the pinned main checkout's, or the managed pair.
use crate::{
    host_command,
    hosts::HostRegistry,
    writer_publish::{is_managed_repository, publication_git, verify_managed_hooks},
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(all(test, unix))]
#[path = "writer_hooks_tests.rs"]
mod tests;

/// The registry that names this host's pinned main checkout.
pub fn host_registry() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    crate::host_projection::config_dir(&home).join("hosts.json")
}

/// Set the hooks directory in this worktree's own scope, which wins over shared configuration.
pub fn set_hooks_path(checkout: &Path, hooks: &Path) -> Result<(), String> {
    git(checkout, &["config", "extensions.worktreeConfig", "true"])?;
    let hooks = hooks.to_str().ok_or("non-UTF8 hooks path")?;
    git(checkout, &["config", "--worktree", "core.hooksPath", hooks]).map(drop)
}

/// Refuse a plangraph clone whose effective hooks are neither pinned nor the managed pair.
pub fn require(checkout: &Path, registry: &Path) -> Result<(), String> {
    let Some(root) = plangraph_root(checkout) else {
        return Ok(());
    };
    if verify_managed_hooks(&root).is_ok() {
        return Ok(());
    }
    let pinned = pinned_hooks(registry)?;
    let effective = root.join(git(
        &root,
        &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
    )?);
    if effective.canonicalize().ok() == pinned.canonicalize().ok() {
        return Ok(());
    }
    let (root, pinned) = (quoted(&root), quoted(&pinned));
    Err(format!(
        "writer hooks missing: {root} does not run {pinned}; repair with: \
         git -C {root} config extensions.worktreeConfig true && \
         git -C {root} config --worktree core.hooksPath {pinned}"
    ))
}

/// Point a plangraph clone at the pinned hooks unless it already runs accepted ones.
pub fn arm(checkout: &Path, registry: &Path) -> Result<(), String> {
    let Some(root) = plangraph_root(checkout) else {
        return Ok(());
    };
    if require(&root, registry).is_ok() {
        return Ok(());
    }
    let pinned = pinned_hooks(registry)?;
    let directories = git(
        &root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-dir",
            "--git-common-dir",
        ],
    )?;
    let mut directories = directories.lines();
    // A clone's own setting also reaches the worktrees added from it later; a linked worktree
    // must not rewrite the configuration it shares.
    if directories.next() == directories.next() {
        let hooks = pinned.to_str().ok_or("non-UTF8 hooks path")?;
        git(&root, &["config", "core.hooksPath", hooks])?;
    }
    set_hooks_path(&root, &pinned)?;
    require(&root, registry)
}

/// Hooks of the main checkout this host's registry pins.
fn pinned_hooks(registry: &Path) -> Result<PathBuf, String> {
    let hosts = HostRegistry::load(registry).map_err(|error| {
        format!("writer hooks: cannot read the host registry that pins the main checkout: {error}")
    })?;
    let root = &hosts
        .self_host()
        .repos
        .get("plangraph")
        .ok_or("writer hooks: the host registry names no plangraph checkout")?
        .root;
    let hooks = Path::new(root).join("tools/hooks");
    if !hooks.join("pre-push").is_file() {
        return Err(format!(
            "writer hooks: the pinned checkout {root} has no tools/hooks/pre-push"
        ));
    }
    Ok(hooks)
}

/// The checkout holding `directory`, when it is one of this repository's.
fn plangraph_root(directory: &Path) -> Option<PathBuf> {
    let root = PathBuf::from(git(directory, &["rev-parse", "--show-toplevel"]).ok()?);
    is_managed_repository(&root).then_some(root)
}

/// Run one bounded Git command outside any inherited hook environment.
fn git(checkout: &Path, args: &[&str]) -> Result<String, String> {
    let output = host_command::capture_with_environment(
        publication_git(checkout).args(args),
        Duration::from_secs(20),
    )
    .map_err(|error| format!("writer hooks: git {}: {error}", args[0]))?;
    if !output.status.success() {
        return Err(format!(
            "writer hooks: git {} failed: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned())
}

/// One shell word for the repair command.
fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}
