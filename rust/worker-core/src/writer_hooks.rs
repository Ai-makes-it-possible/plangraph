//! A writer launch installs the managed Git hooks for its own worktree; a push from a plangraph
//! worktree without checked hooks is refused.
use crate::{
    host_command,
    hosts::HostRegistry,
    writer_publish::{
        is_managed_repository, policy_lease, publication_git, resolve_protected_base,
        stage_executable, MANAGED_HOOK_VERSION, PREVIOUS_MANAGED_HOOK_VERSION,
    },
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::Duration,
};

#[cfg(all(test, unix))]
#[path = "writer_hooks_tests.rs"]
mod tests;

#[path = "writer_hooks_native.rs"]
mod native;
pub use native::verify_native_checkout;

const REPAIR: &str = "writer hooks missing or unsafe: install managed hooks with commit-msg --install-managed CHECKOUT";

/// The registry that names this host's pinned main checkout.
pub fn host_registry() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    crate::host_projection::config_dir(&home).join("hosts.json")
}

/// Require managed or pinned hooks, upgrading an owned prior generation from the host build.
pub fn require(checkout: &Path, registry: &Path) -> Result<(), String> {
    let Some(root) = plangraph_root(checkout)? else {
        return Ok(());
    };
    if let Ok((_, version)) = managed_generation(&root) {
        if version == MANAGED_HOOK_VERSION {
            return Ok(());
        }
        let source = pinned_root(registry)?;
        let mut cargo = Command::new("cargo");
        if let Some(path) = crate::cargo_bin::managed_hook_path() {
            cargo.env("PATH", path);
        }
        let _lease = policy_lease(&source, &mut cargo)?;
        let installer = PublicationInstaller::stage(&source, cargo, |path| Command::new(path))?;
        return installer.refresh(&root, |path| Command::new(path));
    }
    let pinned = pinned_root(registry)?;
    if canonical(&effective_hooks(&root)?)
        .is_some_and(|hooks| canonical(&pinned.join("tools/hooks")).as_ref() == Some(&hooks))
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

/// Give the plangraph worktree a launch starts in the managed hooks of the pinned checkout.
pub fn arm(checkout: &Path, registry: &Path, mut cargo: Command) -> Result<(), String> {
    let Some(root) = plangraph_root(checkout)? else {
        return Ok(());
    };
    let source = pinned_root(registry)?;
    let _lease = policy_lease(&source, &mut cargo)?;
    install(&source, &root, cargo, |installer| Command::new(installer))
}

/// Build `commit-msg` from the checkout `source` and let it install the managed hooks of
/// `checkout`: the one installer behind every writer launch.
pub fn install(
    source: &Path,
    checkout: &Path,
    cargo: Command,
    run: impl FnOnce(&Path) -> Command,
) -> Result<(), String> {
    let installer = build_installer(source, cargo)?;
    install_built(checkout, run(&installer))
}

/// Build the one managed hook installer from the host's source checkout.
fn build_installer(source: &Path, mut cargo: Command) -> Result<PathBuf, String> {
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
    // The build clock counts a build that stands still, not the compiling of a cold target.
    let built = crate::build_clock::run(
        &mut cargo,
        crate::build_clock::IDLE,
        crate::build_clock::HARD,
    )
    .map_err(|error| format!("prepare writer hooks: {error}"))?;
    if !built.status.success() {
        return Err(format!(
            "prepare writer hooks: {}",
            crate::redact::redact(String::from_utf8_lossy(&built.stderr).trim())
        ));
    }
    built
        .stdout
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
        .find(|row| row["reason"] == "compiler-artifact" && row["target"]["name"] == "commit-msg")
        .and_then(|row| row["executable"].as_str().map(PathBuf::from))
        .ok_or_else(|| "prepare writer hooks: Cargo named no commit-msg executable".into())
}

/// Run the checked installer, then validate the pair it made effective.
fn install_built(checkout: &Path, mut installer: Command) -> Result<(), String> {
    finished(
        installer.arg("--install-managed").arg(checkout),
        Duration::from_secs(60),
    )?;
    verify_managed_hooks(checkout)
}

/// A private copy of the current installer built on the host, before taking writer control.
pub struct PublicationInstaller {
    executable: tempfile::TempPath,
    _directory: tempfile::TempDir,
}

impl PublicationInstaller {
    /// Stage and check the installer protocol before it can change an owned hook generation.
    pub fn stage(
        source: &Path,
        cargo: Command,
        run: impl FnOnce(&Path) -> Command,
    ) -> Result<Self, String> {
        let source_installer = build_installer(source, cargo)?;
        #[cfg(target_os = "linux")]
        let home = crate::writer_publish::native_preparation_home()?;
        #[cfg(not(target_os = "linux"))]
        let home = std::env::temp_dir();
        let dir = crate::run::record_io::private_temp_dir(&home, "pg-writer-installer-", "")
            .map_err(|_| "prepare writer hooks: cannot allocate private installer directory")?;
        let executable = stage_executable(&source_installer, Some(dir.path()))
            .map_err(|_| "prepare writer hooks: cannot stage commit-msg installer")?;
        let version = finished(
            run(&executable).arg("--managed-version"),
            Duration::from_secs(60),
        )?;
        if text(&version) != MANAGED_HOOK_VERSION {
            return Err("prepare writer hooks: install the current managed hook tools".into());
        }
        Ok(Self {
            executable,
            _directory: dir,
        })
    }

    /// Verify the current pair against the host build or replace it through the managed installer.
    pub fn refresh(
        &self,
        checkout: &Path,
        run: impl FnOnce(&Path) -> Command,
    ) -> Result<(), String> {
        let expected =
            fs::read(&self.executable).map_err(|_| "cannot read staged hook installer")?;
        if installed_pair(checkout, &expected)? {
            return Ok(());
        }
        verify_install_inputs(checkout)?;
        install_built(checkout, run(&self.executable))?;
        if !installed_pair(checkout, &expected)? {
            return Err(
                "prepare writer hooks: installed pair differs from the checked installer".into(),
            );
        }
        Ok(())
    }
}

/// Check that both installer inputs came from a single protected revision.
fn verify_install_inputs(checkout: &Path) -> Result<(), String> {
    let base = resolve_protected_base(checkout)?;
    let verify = |revision: &str| {
        for path in ["tools/ci_commit_gate.py", "tools/hooks/pre-push"] {
            let file = checkout.join(path);
            let entry = git(checkout, &["ls-tree", revision, "--", path])?;
            let protected = bounded(checkout, &["show", &format!("{revision}:{path}")])?;
            if !protected.status.success()
                || !(entry.starts_with("100644 blob ") || entry.starts_with("100755 blob "))
                || !file.symlink_metadata().is_ok_and(|meta| meta.is_file())
                || canonical(&file).as_ref() != Some(&file)
                || !fs::read(&file).is_ok_and(|bytes| bytes == protected.stdout)
            {
                return Err(format!(
                    "prepare writer hooks: unchecked installer input {path}"
                ));
            }
        }
        Ok(())
    };
    let Err(refusal) = verify(&base) else {
        return Ok(());
    };
    // A writer may still contain the checked hook inputs it inherited before main moved.
    // Require one unambiguous common ancestor and check both files against that same tree.
    let inherited = git(checkout, &["merge-base", "--all", &base, "HEAD"])?;
    if inherited == base || inherited.contains('\n') || inherited.is_empty() {
        return Err(refusal);
    }
    verify(&inherited)
}

/// Require the current safe managed pair before running Git or a writer turn.
pub fn verify_managed_hooks(checkout: &Path) -> Result<(), String> {
    if needs_managed_upgrade(checkout)? {
        return Err(REPAIR.into());
    }
    Ok(())
}

/// Accept only a complete owned generation and indicate whether it uses the prior protocol.
pub fn needs_managed_upgrade(checkout: &Path) -> Result<bool, String> {
    managed_generation(checkout).map(|(_, version)| version == PREVIOUS_MANAGED_HOOK_VERSION)
}

/// Verify the effective pair and its marker in this checkout's own Git directory.
fn managed_generation(checkout: &Path) -> Result<(PathBuf, String), String> {
    let root = canonical(checkout).ok_or(REPAIR)?;
    let hooks = effective_hooks(&root)?;
    let git_dir = native::checkout_git_dir(&root).ok_or(REPAIR)?;
    let marker = hooks.join(".managed-version");
    let commit = hooks.join("commit-msg");
    let push = hooks.join("pre-push");
    if hooks.parent() != Some(git_dir.as_path())
        || canonical(&hooks).as_ref() != Some(&hooks)
        || !hooks.symlink_metadata().is_ok_and(|meta| meta.is_dir())
        || [&marker, &commit, &push]
            .into_iter()
            .any(|path| !path.symlink_metadata().is_ok_and(|meta| meta.is_file()))
        || !crate::env_check::can_execute(&commit)
        || !crate::env_check::can_execute(&push)
    {
        return Err(REPAIR.into());
    }
    let version = fs::read_to_string(marker).map_err(|_| REPAIR)?;
    let contents = fs::read(commit).map_err(|_| REPAIR)?;
    if ![MANAGED_HOOK_VERSION, PREVIOUS_MANAGED_HOOK_VERSION].contains(&version.as_str())
        || !contents
            .windows(version.len())
            .any(|window| window == version.as_bytes())
        || fs::read(push).map_err(|_| REPAIR)? != contents
    {
        return Err(REPAIR.into());
    }
    Ok((hooks, version))
}

/// Compare both executable files to the checked installer without running either hook.
fn installed_pair(checkout: &Path, expected: &[u8]) -> Result<bool, String> {
    let (hooks, version) = managed_generation(checkout)?;
    Ok(version == MANAGED_HOOK_VERSION
        && fs::read(hooks.join("commit-msg")).is_ok_and(|installed| installed == expected))
}

/// Use the canonical spelling Git accepts on this host.
fn canonical(path: &Path) -> Option<PathBuf> {
    path.canonicalize()
        .ok()
        .map(|path| crate::workspace_launch::git_worktree_path(&path))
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
