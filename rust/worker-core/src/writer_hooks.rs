//! One rule for a writer clone's Git hooks: the managed set, installed for the whole clone.
use crate::{
    host_command,
    hosts::HostRegistry,
    writer_publish::{is_managed_repository, policy_lease, publication_git, verify_managed_hooks},
};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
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

/// Set the hooks directory for the whole clone. This worktree's own setting would hide it.
pub fn set_hooks_path(checkout: &Path, hooks: &Path) -> Result<(), String> {
    let extension = setting(
        checkout,
        &[
            "--type=bool",
            "--local",
            "--get",
            "extensions.worktreeConfig",
        ],
    )?;
    // Without the extension `--worktree` names the shared file.
    if extension.as_deref() == Some("true")
        && setting(checkout, &["--worktree", "--get-all", "core.hooksPath"])?.is_some()
    {
        git(
            checkout,
            &["config", "--worktree", "--unset-all", "core.hooksPath"],
        )?;
    }
    let hooks = hooks.to_str().ok_or("non-UTF8 hooks path")?;
    if setting(checkout, &["--local", "--get", "core.hooksPath"])?.as_deref() != Some(hooks) {
        git(
            checkout,
            &[
                "config",
                "--local",
                "--replace-all",
                "core.hooksPath",
                hooks,
            ],
        )?;
    }
    Ok(())
}

/// Refuse a plangraph clone that runs neither the managed hooks nor the pinned checkout's.
pub fn require(checkout: &Path, registry: &Path) -> Result<(), String> {
    let Some(root) = plangraph_root(checkout)? else {
        return Ok(());
    };
    if verify_managed_hooks(&root).is_ok() {
        return Ok(());
    }
    let pinned = pinned_root(registry)?;
    if effective_hooks(&root)?.canonicalize().ok() == pinned.join("tools/hooks").canonicalize().ok()
    {
        return Ok(());
    }
    let (root, pinned) = (quoted(&root), quoted(&pinned));
    Err(format!(
        "writer hooks missing: {root} runs no checked hooks; repair with: \
         cd {pinned} && cargo run --quiet --locked --manifest-path rust/Cargo.toml \
         -p pg-hook --bin commit-msg -- --install-managed {root}"
    ))
}

/// Give a plangraph clone the managed hooks, built from the pinned main checkout, unless its
/// clone-wide setting runs them already.
pub fn arm(checkout: &Path, registry: &Path, mut cargo: Command) -> Result<(), String> {
    let Some(root) = plangraph_root(checkout)? else {
        return Ok(());
    };
    if verify_managed_hooks(&root).is_ok() {
        if let Some(shared) = setting(&root, &["--local", "--get", "core.hooksPath"])? {
            if root.join(shared).canonicalize().ok() == effective_hooks(&root)?.canonicalize().ok()
            {
                return Ok(());
            }
        }
    }
    let source = pinned_root(registry)?;
    let _lease = policy_lease(&source, &mut cargo)?;
    install(&source, &root, cargo, |installer| Command::new(installer))
}

/// Build `commit-msg` from the checkout `source` and let it install the managed hooks of
/// `checkout`: the one installer behind every writer launch.
pub fn install(
    source: &Path,
    checkout: &Path,
    mut cargo: Command,
    run: impl FnOnce(&Path) -> Command,
) -> Result<(), String> {
    cargo.current_dir(source).args([
        "build",
        "--locked",
        "--manifest-path",
        "rust/Cargo.toml",
        "-p",
        "pg-hook",
        "--bin",
        "commit-msg",
        "--message-format=json-render-diagnostics",
    ]);
    let built = finished(&mut cargo, Duration::from_secs(540))?;
    let installer = built
        .stdout
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
        .find(|row| row["reason"] == "compiler-artifact" && row["target"]["name"] == "commit-msg")
        .and_then(|row| row["executable"].as_str().map(PathBuf::from))
        .ok_or("prepare writer hooks: Cargo named no commit-msg executable")?;
    finished(
        run(&installer).arg("--install-managed").arg(checkout),
        Duration::from_secs(60),
    )?;
    verify_managed_hooks(checkout)
}

/// Run one step of the installation under a time limit.
fn finished(command: &mut Command, limit: Duration) -> Result<Output, String> {
    let output = host_command::capture_with_environment(command, limit)
        .map_err(|error| format!("prepare writer hooks: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "prepare writer hooks: {}",
            crate::redact::redact(String::from_utf8_lossy(&output.stderr).trim())
        ));
    }
    Ok(output)
}

/// The main checkout this host's registry pins, with hooks Git would run.
fn pinned_root(registry: &Path) -> Result<PathBuf, String> {
    let hosts = HostRegistry::load(registry).map_err(|error| {
        format!("writer hooks: cannot read the host registry that pins the main checkout: {error}")
    })?;
    let root = &hosts
        .self_host()
        .repos
        .get("plangraph")
        .ok_or("writer hooks: the host registry names no plangraph checkout")?
        .root;
    let hook = Path::new(root).join("tools/hooks/pre-push");
    if !(hook.is_file() && crate::env_check::is_executable(&hook)) {
        return Err(format!(
            "writer hooks: the pinned checkout {root} has no runnable tools/hooks/pre-push"
        ));
    }
    Ok(PathBuf::from(root))
}

/// The checkout holding `directory`, when it is one of this repository's. A Git failure refuses.
fn plangraph_root(directory: &Path) -> Result<Option<PathBuf>, String> {
    let root = PathBuf::from(git(directory, &["rev-parse", "--show-toplevel"])?);
    Ok(is_managed_repository(&root).then_some(root))
}

/// The hooks directory Git uses for this worktree.
fn effective_hooks(root: &Path) -> Result<PathBuf, String> {
    git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
    )
    .map(|hooks| root.join(hooks))
}

/// One configuration value, or None when it is unset.
fn setting(checkout: &Path, args: &[&str]) -> Result<Option<String>, String> {
    let output = bounded(checkout, &[&["config"], args].concat())?;
    match output.status.code() {
        Some(0) => Ok(Some(text(&output))),
        Some(1) => Ok(None),
        _ => Err(failed("config", &output)),
    }
}

/// Run one Git command that has to succeed.
fn git(checkout: &Path, args: &[&str]) -> Result<String, String> {
    let output = bounded(checkout, args)?;
    if !output.status.success() {
        return Err(failed(args[0], &output));
    }
    Ok(text(&output))
}

/// Run one bounded Git command outside any inherited hook environment.
fn bounded(checkout: &Path, args: &[&str]) -> Result<Output, String> {
    host_command::capture_with_environment(
        publication_git(checkout).args(args),
        Duration::from_secs(20),
    )
    .map_err(|error| format!("writer hooks: git {}: {error}", args[0]))
}

/// Git's answer without its final newline.
fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned()
}

/// Name the Git command that refused.
fn failed(verb: &str, output: &Output) -> String {
    format!(
        "writer hooks: git {verb} failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    )
}

/// One shell word for the repair command.
fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}
