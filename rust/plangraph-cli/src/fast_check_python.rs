//! Resolve pytest independently of the shell that started the worker.

use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

/// Keep the interpreter symlink intact because Python discovers its virtualenv through argv[0].
fn virtualenv(root: &Path) -> PathBuf {
    root.join(if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    })
}

/// The first registered worktree is the primary checkout, including for detached check children.
fn main_worktree(root: &Path) -> Option<PathBuf> {
    let listed =
        pg_worker_core::git::git_bytes(root, &["worktree", "list", "--porcelain", "-z"]).ok()?;
    let row = listed
        .split(|byte| *byte == 0)
        .next()?
        .strip_prefix(b"worktree ")?;
    Some(PathBuf::from(std::str::from_utf8(row).ok()?))
}

/// Choose an interpreter that can run pytest's version command in isolation and identify attempted locations on failure.
pub(super) fn resolve(root: &Path) -> super::Result<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let name = if cfg!(windows) {
        "python3.exe"
    } else {
        "python3"
    };
    let first_on_path = env::split_paths(&path)
        .map(|dir| root.join(dir).join(name))
        .find(|path| path.is_file());
    let mut paths = vec![virtualenv(root)];
    if let Some(main) = main_worktree(root) {
        paths.push(virtualenv(&main));
    }
    paths.extend(
        env::var_os("PLANGRAPH_PYTHON")
            .filter(|value| !value.is_empty())
            .map(|value| {
                let specified = PathBuf::from(&value);
                if specified.components().count() > 1 || specified.is_absolute() {
                    root.join(specified)
                } else {
                    explicit_program(&path, value).unwrap_or(specified)
                }
            }),
    );
    paths.extend(first_on_path);
    paths.dedup();
    let empty_config = if cfg!(windows) { "NUL" } else { "/dev/null" };
    for python in &paths {
        if !python.is_file() {
            continue;
        }
        let mut command = Command::new(python);
        command
            .current_dir(root)
            .args([
                "-I",
                "-m",
                "pytest",
                "--version",
                "-c",
                empty_config,
                "--noconftest",
            ])
            .env_remove("PYTEST_ADDOPTS")
            .env_remove("PYTEST_PLUGINS")
            .env("PYTEST_DISABLE_PLUGIN_AUTOLOAD", "1");
        if pg_worker_core::host_command::capture(&mut command, Duration::from_secs(10))
            .is_ok_and(|output| output.status.success())
        {
            let state = crate::keeper_state_artifact::CRATE_PATH;
            if root.join(state).is_file() {
                stage_keeper_state(root, python)?;
            }
            return Ok(python.clone());
        }
    }
    let tried = paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!("pytest is unavailable in {tried}. Install pytest in the checkout virtualenv or set PLANGRAPH_PYTHON to an interpreter with pytest."))
}

/// Stage the library from this check's own Cargo build before importing the package.
fn stage_keeper_state(root: &Path, python: &Path) -> super::Result<()> {
    use crate::keeper_state_artifact as state;
    let mut build = Command::new("cargo");
    build.current_dir(root).args([
        "build",
        "--locked",
        "--manifest-path",
        "rust/Cargo.toml",
        "-p",
        "pg-keeper-state",
        "--features",
        "extension-module",
        "--message-format=json-render-diagnostics",
    ]);
    let output = pg_worker_core::host_command::capture(&mut build, Duration::from_secs(120))
        .map_err(|error| format!("build Keeper state extension: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "build Keeper state extension: {}",
            pg_worker_core::redact::redact(String::from_utf8_lossy(&output.stderr).trim())
        ));
    }
    let messages = String::from_utf8_lossy(&output.stdout);
    let artifact = messages
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|row| {
            row["reason"] == "compiler-artifact" && row["target"]["name"] == "pg_keeper_state"
        })
        .find_map(|row| {
            row["filenames"]
                .as_array()?
                .iter()
                .filter_map(|path| path.as_str())
                .find(|path| path.ends_with(env::consts::DLL_SUFFIX))
                .map(PathBuf::from)
        })
        .ok_or("Keeper state extension build reported no dynamic library")?;
    let record = state::Artifact::from_file(&artifact, "working-tree")
        .map_err(|error| format!("record Keeper state extension: {error}"))?;
    state::stage_and_probe(&mut Command::new(python), root, &artifact, &record)
        .map_err(|error| format!("stage Keeper state extension: {error}"))
}

/// Look up a bare explicit program in the existing PATH without reordering its entries.
fn explicit_program(path: &std::ffi::OsStr, name: OsString) -> Option<PathBuf> {
    env::split_paths(path)
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
}
