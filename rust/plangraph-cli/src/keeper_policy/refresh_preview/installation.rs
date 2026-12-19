//! Resolve the installed Keeper interpreter and its shared library.
use super::{Object, Options, Python, Result};
use pg_worker_core::host_command::capture_with_environment_until;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Resolve the explicit interpreter while preserving symlinks that identify a venv.
pub(super) fn interpreter(options: &Options) -> Result<PathBuf> {
    let choice = options
        .python
        .clone()
        .or_else(|| std::env::var_os("PG_KEEPER_PYTHON").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/usr/bin/python3"));
    if choice.components().count() > 1 {
        return std::path::absolute(choice).map_err(|_| "invalid Keeper Python path".into());
    }
    let path = std::env::var_os("PATH").ok_or("cannot locate Keeper Python without PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(&choice))
        .find(|path| path.is_file())
        .ok_or_else(|| "cannot locate the selected Keeper Python executable on PATH".into())
}

/// A venv executable must load its own site-packages even if the executable is a symlink.
pub(super) fn validate_prefix(py: &Python, sys: &Object<'_>, executable: &Path) -> Result<()> {
    if let Some(venv) = executable
        .parent()
        .and_then(Path::parent)
        .filter(|path| path.join("pyvenv.cfg").is_file())
    {
        let prefix = py.decode(&sys.attr("prefix")?)?;
        if venv.canonicalize().ok() != Path::new(&prefix).canonicalize().ok() {
            return Err(format!(
                "selected Keeper virtualenv {} was not activated (Python prefix {prefix})",
                venv.display()
            ));
        }
    }
    Ok(())
}

/// Locate the shared library belonging to the Python interpreter used by Keeper.
pub(super) fn shared_library(executable: &Path) -> Result<PathBuf> {
    let mut command = Command::new(executable);
    command.args(["-m", "sysconfig"]).stdin(Stdio::null());
    let output =
        capture_with_environment_until(&mut command, Instant::now() + Duration::from_secs(10))
            .map_err(|_| "cannot query the Keeper Python installation")?;
    if !output.status.success() {
        if !output.stderr.is_empty() {
            eprintln!(
                "{}",
                pg_worker_core::redact::redact(&String::from_utf8_lossy(&output.stderr))
            );
        }
        return Err("cannot query the Keeper Python installation".into());
    }
    let output =
        String::from_utf8(output.stdout).map_err(|_| "invalid Keeper Python configuration")?;
    let get = |key: &str| {
        output.lines().find_map(|line| {
            let (name, value) = line.trim().split_once(" = ")?;
            (name == key).then_some(value.trim_matches(['"', '\'']))
        })
    };
    let directory = get("LIBDIR").ok_or("Keeper Python has no library directory")?;
    let name = get("INSTSONAME")
        .or_else(|| get("LDLIBRARY"))
        .ok_or("Keeper Python has no shared library")?;
    Ok(Path::new(directory).join(name))
}
