//! Install hooks in the common Git directory and replay Git's exact pre-push input.
use pg_hook::pre_push::{self, MANAGED_POLICY, MANAGED_REMOTE};
use pg_worker_core::writer_publish;
use std::{
    ffi::OsStr,
    fs,
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const CUSTOM_COMMIT: &str = "custom-commit-msg";
const CUSTOM_PUSH: &str = "custom-pre-push";
const INPUT_LIMIT: u64 = 1024 * 1024;
/// Hook folders under the common Git directory, which outlive every worktree.
const HOOK_ROOT: &str = "pg-managed-hooks";
/// Folder name prefix of installs made inside one worktree's Git directory.
const OLD_PREFIX: &str = "pg-managed-hooks-";
const LOCK_WAIT: Duration = Duration::from_secs(10);

/// Check the installed hook name without resolving the executable link.
pub(super) fn invoked_as(name: &str) -> bool {
    std::env::args_os()
        .next()
        .as_deref()
        .and_then(|path| Path::new(path).file_name())
        == Some(OsStr::new(name))
}

/// Publish a complete managed worktree hook directory before setting its config.
pub(super) fn install(root: &Path) -> Result<i32> {
    let root = root.canonicalize()?;
    let hook_root = rev_path(&root, "--git-common-dir")?.join(HOOK_ROOT);
    let effective = rev_path(&root, "hooks")?;
    let old_managed = effective.join(".managed-version").is_file();
    let stock = root.join("tools/hooks");
    let legacy = stock.join("pre-push").canonicalize()?;
    let executable = std::env::current_exe()?;
    let binary = fs::read(&executable)?;
    let gate = fs::read(root.join("tools/ci_commit_gate.py"))?;
    if old_managed
        && effective.parent() == Some(hook_root.as_path())
        && writer_publish::verify_managed_hooks(&root).is_ok()
        && same_file(&effective.join("commit-msg"), &binary)
        && same_file(&effective.join(super::GATE_SNAPSHOT), &gate)
        && reusable_pre_commit(&effective.join("pre-commit"), &hook_root, &binary)?
    {
        println!("Git managed hooks installed: {}", effective.display());
        return Ok(0);
    }
    fs::create_dir_all(&hook_root)?;
    let temp = tempfile::Builder::new()
        .prefix("new-")
        .tempdir_in(&hook_root)?;
    let hooks = temp.path();
    let existing = match fs::read_dir(&effective) {
        Ok(entries) => Some(entries),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    for path in existing.into_iter().flatten() {
        let path = path?.path();
        let Some(name) = path.file_name().and_then(OsStr::to_str) else {
            continue;
        };
        if name.starts_with('.') || name.ends_with(".sample") {
            continue;
        }
        let alias = match name {
            "commit-msg"
                if old_managed
                    || (effective == stock && super::should_install_pre_commit(&path)?) =>
            {
                continue
            }
            "pre-push" if old_managed || path.canonicalize().ok().as_ref() == Some(&legacy) => {
                continue
            }
            "pre-commit" if managed_pre_commit(&path, &hook_root)? => continue,
            "commit-msg" => CUSTOM_COMMIT,
            "pre-push" => CUSTOM_PUSH,
            _ => name,
        };
        if path.is_file() || path.is_symlink() {
            preserve(&path, &hooks.join(alias))?;
        }
    }
    let commit = hooks.join("commit-msg");
    pg_worker_core::run::record_io::atomic_write_private(&commit, &binary)?;
    fs::set_permissions(&commit, fs::metadata(&executable)?.permissions())?;
    for name in ["pre-push", "pre-commit"] {
        let path = hooks.join(name);
        if !path.exists() && !path.is_symlink() {
            fs::hard_link(&commit, path)?;
        }
    }
    pg_worker_core::run::record_io::atomic_write_private(&hooks.join(super::GATE_SNAPSHOT), &gate)?;
    pg_worker_core::run::record_io::atomic_write_private(
        &hooks.join(".managed-version"),
        writer_publish::MANAGED_HOOK_VERSION.as_bytes(),
    )?;
    let installed = publish(temp, &hook_root)?;
    set_worktree_hooks(&root, installed.as_os_str())?;
    println!("Git managed hooks installed: {}", installed.display());
    Ok(0)
}

/// Enable per-worktree settings when needed and point this worktree at `hooks`.
pub(super) fn set_worktree_hooks(root: &Path, hooks: &OsStr) -> Result<()> {
    let shared = writer_publish::publication_git(root)
        .args([
            "config",
            "--local",
            "--bool",
            "--get",
            "extensions.worktreeConfig",
        ])
        .output()?;
    if !(shared.status.success() && shared.stdout.starts_with(b"true")) {
        config_write(
            root,
            &["extensions.worktreeConfig".as_ref(), "true".as_ref()],
        )?;
    }
    config_write(
        root,
        &["--worktree".as_ref(), "core.hooksPath".as_ref(), hooks],
    )
}

/// Run one Git config write, waiting while another process holds the lock.
fn config_write(root: &Path, args: &[&OsStr]) -> Result<()> {
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        let output = writer_publish::publication_git(root)
            .env("LC_ALL", "C")
            .arg("config")
            .args(args)
            .output()?;
        if output.status.success() {
            return Ok(());
        }
        let locked = String::from_utf8_lossy(&output.stderr).contains("could not lock config file");
        if !locked || Instant::now() >= deadline {
            return Err(super::WORKTREE_CONFIG_ERROR.into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Describe a hook folder by its entries: a link by its target, a file by its content.
fn manifest(folder: &Path) -> std::io::Result<String> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let content = if path.is_symlink() {
            format!("link {:?}", fs::read_link(&path)?)
        } else {
            format!(
                "file {}",
                pg_worker_core::hash::hash_bytes(&fs::read(&path)?)
            )
        };
        entries.push(format!("{:?} {content}", path.file_name()));
    }
    entries.sort();
    Ok(entries.join("\n"))
}

/// Give a complete folder the name of its content, or use the folder already holding it.
/// No folder is replaced or deleted, because a worktree may point at it.
fn publish(temp: tempfile::TempDir, root: &Path) -> Result<PathBuf> {
    let wanted = manifest(temp.path())?;
    let digest = pg_worker_core::hash::hash_bytes(wanted.as_bytes());
    let digest = digest.get(..16).ok_or("short hook digest")?;
    for attempt in 0..64 {
        let folder = match attempt {
            0 => root.join(digest),
            _ => root.join(format!("{digest}-{attempt}")),
        };
        if fs::symlink_metadata(&folder).is_err() {
            match fs::rename(temp.path(), &folder) {
                Ok(()) => {
                    let _moved = temp.keep();
                    return Ok(folder);
                }
                Err(error) if !folder.is_dir() => return Err(error.into()),
                // Another install took the name first; compare its content below.
                Err(_) => {}
            }
        }
        if folder.is_dir() && manifest(&folder)? == wanted {
            return Ok(folder);
        }
    }
    Err("no free managed hook folder name".into())
}

/// Compare an installed file without changing it.
fn same_file(path: &Path, expected: &[u8]) -> bool {
    fs::read(path).is_ok_and(|bytes| bytes == expected)
}

/// Recognize managed copies and older symlinks that point to a managed copy.
fn managed_pre_commit(path: &Path, hook_root: &Path) -> std::io::Result<bool> {
    if path.is_symlink() {
        return match path.canonicalize() {
            Ok(target) => super::should_install_pre_commit(&target),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let target = link_destination(path)?;
                // Managed generations reserve commit-msg for their own executable.
                // A missing generic pre-commit target could belong to a custom hook.
                Ok(target.file_name() == Some(OsStr::new("commit-msg"))
                    && target.parent().is_some_and(|parent| {
                        parent.canonicalize().is_ok_and(|parent| {
                            let old = parent
                                .file_name()
                                .is_some_and(|name| name.to_string_lossy().starts_with(OLD_PREFIX));
                            (old || parent.parent() == Some(hook_root))
                                && parent.join(".managed-version").is_file()
                        })
                    }))
            }
            Err(error) => Err(error),
        };
    }
    super::should_install_pre_commit(path)
}

/// Reuse a generation if its pre-commit hook is current or owned by the user.
fn reusable_pre_commit(path: &Path, hook_root: &Path, binary: &[u8]) -> std::io::Result<bool> {
    Ok(if managed_pre_commit(path, hook_root)? {
        !path.is_symlink() && same_file(path, binary)
    } else {
        path.is_file() || path.is_symlink()
    })
}

/// Resolve worktree Git paths with an absolute result even when hooksPath is relative.
fn rev_path(root: &Path, key: &str) -> Result<PathBuf> {
    let mut command = writer_publish::publication_git(root);
    command.args(["rev-parse", "--path-format=absolute"]);
    if key == "hooks" {
        command.arg("--git-path");
    }
    let output = command.arg(key).output()?;
    if !output.status.success() {
        return Err("cannot resolve worktree Git paths".into());
    }
    let path = PathBuf::from(std::str::from_utf8(&output.stdout)?.trim_end());
    Ok(root.join(path))
}

/// Preserve existing custom hooks at their original implementation paths.
fn preserve(source: &Path, destination: &Path) -> std::io::Result<()> {
    let target = match source.canonicalize() {
        Ok(target) => target,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && source.is_symlink() => {
            let target = link_destination(source)?;
            #[cfg(windows)]
            return std::os::windows::fs::symlink_file(target, destination);
            #[cfg(unix)]
            return std::os::unix::fs::symlink(target, destination);
        }
        Err(error) => return Err(error),
    };
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, destination)
    }
    #[cfg(not(unix))]
    {
        fs::hard_link(target, destination)
    }
}

/// Preserve a relative symlink's meaning when relocating it to another generation.
fn link_destination(path: &Path) -> std::io::Result<PathBuf> {
    let target = fs::read_link(path)?;
    Ok(path.with_file_name(target))
}

/// Retain a custom commit-msg hook before validating its final message.
pub(super) fn custom_commit() -> Result<()> {
    let path = std::env::current_exe()?.with_file_name(CUSTOM_COMMIT);
    if path.is_file()
        && !Command::new(path)
            .args(std::env::args_os().skip(1))
            .status()?
            .success()
    {
        return Err("custom commit-msg hook refused".into());
    }
    Ok(())
}

/// Warm protected policy before letting the legacy pre-push invoke its bounded Rust child.
pub(super) fn push() -> Result<i32> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let [remote, _] = arguments.as_slice() else {
        return Err("invalid pre-push invocation".into());
    };
    let remote = remote.to_str().ok_or("invalid Git remote argument")?;
    let repo = std::env::current_dir()?;
    let mut input = Vec::new();
    std::io::stdin()
        .take(INPUT_LIMIT + 1)
        .read_to_end(&mut input)?;
    if input.len() as u64 > INPUT_LIMIT {
        return Err("pre-push ref input exceeds budget".into());
    }
    let rows = std::str::from_utf8(&input)?;
    let mut updates = Vec::new();
    for row in rows.lines() {
        let fields: Vec<_> = row.split_ascii_whitespace().collect();
        let [_, head, destination, _] = fields.as_slice() else {
            return Err("invalid pre-push ref record".into());
        };
        if pre_push::managed_destination(destination) && !head.bytes().all(|byte| byte == b'0') {
            updates.push((*destination, *head));
        }
    }
    let mut prepared = None;
    if !updates.is_empty() {
        let base = writer_publish::resolve_protected_base(&repo)?;
        let mut managed = false;
        for (destination, head) in updates {
            managed |= pre_push::needs_managed_policy(&repo, destination, &base, head)?;
        }
        if managed {
            let version = pg_worker_core::host_command::capture_with_environment(
                launcher_command("plangraph")
                    .args(["pre-push-open-pr", "--managed-policy-version"])
                    .stdin(Stdio::null()),
                Duration::from_secs(10),
            )
            .map_err(|_| "managed pre-push requires the current plangraph CLI")?;
            if !version.status.success()
                || String::from_utf8_lossy(&version.stdout).trim()
                    != writer_publish::MANAGED_HOOK_VERSION
            {
                return Err("managed pre-push requires the current plangraph CLI".into());
            }
            prepared = Some(writer_publish::prepare_publication(
                &repo,
                &base,
                launcher_command("cargo"),
            )?);
        }
    }
    let custom = std::env::current_exe()?.with_file_name(CUSTOM_PUSH);
    if custom.is_file() && replay(Command::new(custom).args(&arguments), &input)? != 0 {
        return Err("custom pre-push hook refused".into());
    }
    let mut legacy = if let Some(preparation) = &prepared {
        let python = writer_publish::python_interpreter(&repo, None)?;
        let mut command = Command::new(python);
        command
            .args(["-E", "-s", "-B"])
            .arg(preparation.legacy_hook());
        command
    } else {
        Command::new(repo.join("tools/hooks/pre-push"))
    };
    legacy
        .args(&arguments)
        .env_remove(MANAGED_REMOTE)
        .env_remove(MANAGED_POLICY)
        .env(MANAGED_REMOTE, remote);
    if let Some(preparation) = &prepared {
        legacy.env(MANAGED_POLICY, preparation.record());
    }
    replay(&mut legacy, &input)
}

/// Match the legacy hook's Cargo bin lookup for non-login shells.
fn launcher_command(program: &str) -> Command {
    let mut command = Command::new(program);
    if let Some(path) = pg_worker_core::cargo_bin::managed_hook_path() {
        command.env("PATH", path);
    }
    command
}

/// Feed each hook the unmodified ref records with no pipe-writer race.
fn replay(command: &mut Command, bytes: &[u8]) -> Result<i32> {
    let mut input = tempfile::tempfile()?;
    input.write_all(bytes)?;
    input.rewind()?;
    let status = pg_worker_core::host_command::stream_until(
        command.stdin(Stdio::from(input)),
        std::time::Instant::now() + Duration::from_secs(540),
    )?;
    Ok(status.code().unwrap_or(1))
}
