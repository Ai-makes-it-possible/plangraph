//! Sandbox and environment of the native Codex writer child (AGENT-JAIL step 1).
//!
//! The writer runs `sandbox_mode = "workspace-write"` with network access on (it fetches, builds
//! and starts its own reviewers) and a named list of extra writable roots; its environment is an
//! allowlist, so a host secret that is not named here never reaches Codex or its tools.
pub(crate) use pg_worker_core::host_readiness::{
    writer_git_dirs as git_dirs, writer_sandbox_args as sandbox_args,
};
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

/// Carry the turn's sandbox settings into its no-model probes.
pub(super) fn sandbox_options(writer: &Command) -> impl Iterator<Item = &OsStr> {
    writer
        .get_args()
        .filter(|arg| arg.to_string_lossy().starts_with("sandbox_"))
}

/// Exercise the mounted directories without taking any Git or Cargo lock.
pub(crate) fn probe_write_paths(args: &[String]) -> Result<(), String> {
    let [common, worktree, target] = args else {
        return Err("preflight_write: expected Git directories and Cargo target".into());
    };
    for (label, path) in [
        ("Git common directory", Path::new(common)),
        ("Git worktree directory", Path::new(worktree)),
        ("Cargo target", Path::new(target)),
        ("temporary directory", &std::env::temp_dir()),
    ] {
        tempfile::tempfile_in(path)
            .map_err(|error| format!("preflight_write: {label}: {error}"))?;
    }
    Ok(())
}

/// Run the write probe with the selected Codex binary and the actual turn's sandbox options.
pub(super) fn preflight_writes(
    codex: &Path,
    cwd: &Path,
    tool_path: &str,
    writer: &Command,
) -> Result<(), String> {
    let dirs =
        git_dirs(cwd, Some(tool_path)).map_err(|error| format!("preflight_write: {error}"))?;
    let target = writer
        .get_envs()
        .find_map(|(key, value)| (key == "CARGO_TARGET_DIR").then_some(value).flatten())
        .ok_or("preflight_write: Cargo target is missing")?;
    let executable =
        std::env::current_exe().map_err(|error| format!("preflight_write: {error}"))?;
    let mut command = Command::new(codex);
    apply_env(&mut command, std::env::vars_os(), tool_path);
    command
        .current_dir(cwd)
        .arg("sandbox")
        .args(["-c", "approval_policy=never"]);
    for option in sandbox_options(writer) {
        command.arg("-c").arg(option);
    }
    command
        .arg("--")
        .arg(executable)
        .arg("--child-writer-paths")
        .args(dirs)
        .arg(target);
    let output = pg_worker_core::host_command::capture(&mut command, Duration::from_secs(30))
        .map_err(|error| format!("preflight_write: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(stderr
        .lines()
        .find(|line| line.starts_with("preflight_write:"))
        .unwrap_or("preflight_write: sandbox probe failed")
        .to_owned())
}

/// Exact variable names the writer child receives (no prefix match). `PATH` is set separately from the admitted tool path.
/// Harness auth stays (`CODEX_HOME`, `OPENAI_*`); git, ssh, proxy and TLS settings stay because the
/// writer fetches; build variables stay because it builds.
pub(crate) const ENV_ALLOW: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_COLLATE",
    "LC_CTYPE",
    "LC_MESSAGES",
    "LC_MONETARY",
    "LC_NUMERIC",
    "LC_TIME",
    "LC_ADDRESS",
    "LC_IDENTIFICATION",
    "LC_MEASUREMENT",
    "LC_NAME",
    "LC_PAPER",
    "LC_TELEPHONE",
    "TZ",
    "TMPDIR",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "CODEX_HOME",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "SSH_AUTH_SOCK",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_NOSYSTEM",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "PLANGRAPH_CARGO_TARGET_DIR",
];

fn allowed(name: &OsStr) -> bool {
    name.to_str().is_some_and(|n| {
        ENV_ALLOW.contains(&n)
            || (cfg!(windows)
                && ["SystemRoot", "COMSPEC", "PATHEXT", "USERPROFILE"]
                    .iter()
                    .any(|key| key.eq_ignore_ascii_case(n)))
    })
}

/// Keep Windows uv cache and managed interpreter writes under the admitted run directory.
pub(super) fn windows_uv(command: &mut Command, run: &Path) -> Result<(), String> {
    for (variables, name) in [
        (&["UV_CACHE_DIR"][..], "uv-cache"),
        (&["UV_PYTHON_INSTALL_DIR"][..], "uv-python"),
        (&["TEMP", "TMP"][..], "temp"),
    ] {
        let directory = run.join(name);
        let prepare = || -> std::io::Result<()> {
            std::fs::create_dir_all(&directory)?;
            if !std::fs::symlink_metadata(&directory)?.is_dir() {
                return Err(std::io::Error::other("expected a directory"));
            }
            tempfile::NamedTempFile::new_in(&directory)?.close()
        };
        prepare().map_err(|error| format!("preflight_uv: {}: {error}", variables[0]))?;
        for variable in variables {
            command.env(variable, &directory);
        }
    }
    Ok(())
}

/// The inherited variables the writer child may keep.
pub(crate) fn allowed_env(
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    inherited
        .into_iter()
        .filter(|(name, _)| allowed(name))
        .collect()
}

/// Replace the command's environment with the allowlisted `inherited` variables and `path`.
pub(crate) fn apply_env(
    command: &mut Command,
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
    path: &str,
) {
    command
        .env_clear()
        .envs(allowed_env(inherited))
        .env("PATH", path);
}

/// Extra writable roots: the shared cargo target, the review directory, the run directory and the
/// git directories (the worktree's commits land there). The worktree itself is the workspace root
/// and is writable by the mode.
pub(crate) fn writable_roots(
    cargo_target: &Path,
    reviews: &Path,
    run_dir: &Path,
    git_dirs: &[PathBuf],
) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for root in [cargo_target, reviews, run_dir]
        .into_iter()
        .chain(git_dirs.iter().map(PathBuf::as_path))
    {
        if !roots.iter().any(|known| known == root) {
            roots.push(root.to_path_buf());
        }
    }
    roots
}

#[cfg(test)]
#[path = "native_writer_sandbox_tests.rs"]
mod tests;
