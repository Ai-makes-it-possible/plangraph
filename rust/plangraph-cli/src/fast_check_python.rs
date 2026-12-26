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
    resolve_for(root, false)
}

/// Choose an interpreter that can import the modules used by the examples generator.
pub(super) fn resolve_examples(root: &Path) -> super::Result<PathBuf> {
    resolve_for(root, true)
}

/// Probe each candidate for exactly the requirements of the task.
fn resolve_for(root: &Path, examples: bool) -> super::Result<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let name = if cfg!(windows) {
        "python3.exe"
    } else {
        "python3"
    };
    let on_path = env::split_paths(&path)
        .map(|dir| root.join(dir).join(name))
        .filter(|path| path.is_file());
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
    paths.extend(on_path);
    let mut seen = std::collections::HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
    let empty_config = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let imports = format!(
        "{}; import yaml",
        pg_worker_core::test_postgres::PSYCOPG_PROBE
    );
    for python in &paths {
        if !python.is_file() {
            continue;
        }
        let mut command = Command::new(python);
        command.current_dir(root).arg("-I");
        if examples {
            command.args(["-c", &imports]);
        } else {
            command
                .args([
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
        }
        if pg_worker_core::host_command::capture(&mut command, Duration::from_secs(10))
            .is_ok_and(|output| output.status.success())
        {
            return Ok(python.clone());
        }
    }
    let tried = paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let required = if examples {
        "psycopg and yaml"
    } else {
        "pytest"
    };
    Err(format!("{required} is unavailable in {tried}. Install the modules in the checkout virtualenv or set PLANGRAPH_PYTHON."))
}

/// Look up a bare explicit program in the existing PATH without reordering its entries.
fn explicit_program(path: &std::ffi::OsStr, name: OsString) -> Option<PathBuf> {
    env::split_paths(path)
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
}
