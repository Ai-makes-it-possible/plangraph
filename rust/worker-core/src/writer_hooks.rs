//! A writer launch installs the managed Git hooks for its own worktree; a push from a plangraph
//! worktree without checked hooks is refused.
use crate::{
    host_command,
    hosts::HostRegistry,
    writer_publish::{
        is_managed_repository, policy_lease, publication_git, resolve_protected_base,
        stage_executable, verify_managed_hooks, MANAGED_HOOK_VERSION,
        PREVIOUS_MANAGED_HOOK_VERSION,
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

/// The registry that names this host's pinned main checkout.
pub fn host_registry() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    crate::host_projection::config_dir(&home).join("hosts.json")
}

/// Refuse a plangraph worktree that runs neither the managed hooks nor the pinned checkout's.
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
    let built = finished(&mut cargo, Duration::from_secs(540))?;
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
        let base = resolve_protected_base(checkout)?;
        for path in ["tools/ci_commit_gate.py", "tools/hooks/pre-push"] {
            let file = checkout.join(path);
            let protected = bounded(checkout, &["show", &format!("{base}:{path}")])?;
            if !protected.status.success()
                || !file
                    .symlink_metadata()
                    .is_ok_and(|metadata| metadata.is_file())
                || !fs::read(&file).is_ok_and(|bytes| bytes == protected.stdout)
                || file.canonicalize().ok().as_ref() != Some(&file)
            {
                return Err(format!(
                    "prepare writer hooks: unchecked installer input {path}"
                ));
            }
        }
        install_built(checkout, run(&self.executable))?;
        if !installed_pair(checkout, &expected)? {
            return Err(
                "prepare writer hooks: installed pair differs from the checked installer".into(),
            );
        }
        Ok(())
    }
}

/// Recognize an already-armed generation in this worktree's own Git directory.
pub fn managed_generation(checkout: &Path) -> Result<PathBuf, String> {
    let hooks = effective_hooks(checkout)?;
    let git_dir = git(checkout, &["rev-parse", "--absolute-git-dir"])?;
    let refusal = "writer hooks missing or unsafe: install managed hooks with commit-msg --install-managed CHECKOUT";
    if hooks.parent() != Some(Path::new(&git_dir))
        || hooks.canonicalize().ok().as_ref() != Some(&hooks)
        || !hooks.symlink_metadata().is_ok_and(|meta| meta.is_dir())
        || [".managed-version", "commit-msg", "pre-push"]
            .iter()
            .any(|name| {
                !hooks
                    .join(name)
                    .symlink_metadata()
                    .is_ok_and(|meta| meta.is_file())
            })
    {
        return Err(refusal.into());
    }
    let marker = fs::read_to_string(hooks.join(".managed-version")).map_err(|_| refusal)?;
    if ![MANAGED_HOOK_VERSION, PREVIOUS_MANAGED_HOOK_VERSION].contains(&marker.as_str()) {
        return Err(refusal.into());
    }
    Ok(hooks)
}

/// Compare both executable files to the checked installer without running either hook.
fn installed_pair(checkout: &Path, expected: &[u8]) -> Result<bool, String> {
    let hooks = managed_generation(checkout)?;
    Ok(verify_managed_hooks(checkout).is_ok()
        && ["commit-msg", "pre-push"]
            .iter()
            .all(|name| fs::read(hooks.join(name)).is_ok_and(|installed| installed == expected)))
}

/// Check a native run's assigned location and source before changing its Git configuration.
pub fn verify_native_checkout(
    source: &Path,
    checkout: &Path,
    default: &Path,
    run_id: &str,
    merge: bool,
) -> Result<(), String> {
    use crate::{
        work_copies,
        work_disks::{self, CheckoutKind},
    };
    let refusal = "prepare writer hooks: checkout is not owned by this native run";
    let project = work_copies::project(source).map_err(|_| refusal)?;
    let roots = work_disks::configured_roots();
    let assigned = checkout == default
        || roots
            .filter_map(|root| work_disks::project_root(&root, &project, CheckoutKind::Runs).ok())
            .any(|parent| parent.join(run_id) == checkout);
    if !crate::run::record::valid_run_id(run_id)
        || !assigned
        || checkout.canonicalize().ok().as_deref() != Some(checkout)
        || git(checkout, &["rev-parse", "--show-toplevel"])? != checkout.to_string_lossy()
    {
        return Err(refusal.into());
    }
    let common = |root: &Path| {
        git(
            root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
    };
    let source_common = common(source)?;
    let checkout_common = common(checkout)?;
    if checkout_common == source_common {
        let git_dir = PathBuf::from(git(checkout, &["rev-parse", "--absolute-git-dir"])?);
        let git_file = checkout.join(".git");
        if git_dir.parent() != Some(Path::new(&source_common).join("worktrees").as_path())
            || git_dir.canonicalize().ok().as_ref() != Some(&git_dir)
            || !git_file.symlink_metadata().is_ok_and(|meta| meta.is_file())
            || !fs::read_to_string(git_dir.join("gitdir")).is_ok_and(|link| {
                git_dir.join(link.trim_end()).canonicalize().ok().as_ref() == Some(&git_file)
            })
        {
            return Err(refusal.into());
        }
        let registered = git(source, &["worktree", "list", "--porcelain", "-z"])?;
        if registered.split("\0\0").any(|entry| {
            entry
                .split('\0')
                .next()
                .and_then(|line| line.strip_prefix("worktree "))
                == checkout.to_str()
        }) {
            return Ok(());
        }
    }
    if merge
        && Path::new(&checkout_common) == checkout.join(".git")
        && checkout
            .join(".git")
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_dir())
    {
        let base_pin = format!("refs/plangraph/native/{run_id}/base");
        if git(checkout, &["rev-parse", "--verify", &base_pin])?
            == git(source, &["rev-parse", "--verify", &base_pin])?
            && git(checkout, &["remote", "get-url", "origin"])?
                == git(source, &["remote", "get-url", "origin"])?
        {
            return Ok(());
        }
    }
    Err(refusal.into())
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
