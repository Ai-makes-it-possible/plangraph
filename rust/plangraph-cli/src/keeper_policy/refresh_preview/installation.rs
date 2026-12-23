//! Resolve the installed Keeper interpreter and its shared library.
use super::{Object, Options, Python, Result};
use pg_worker_core::host_command::capture_with_environment_until;
use std::{
    ffi::CStr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Resolve the explicit interpreter while preserving symlinks that identify a venv.
pub(super) fn interpreter(options: &Options) -> Result<PathBuf> {
    executable(options.python.clone())
}

/// Resolve an explicit Python path or the configured Keeper default.
pub(super) fn executable(choice: Option<PathBuf>) -> Result<PathBuf> {
    let choice = choice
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

/// Initialize the matching shared runtime and verify the configured environment.
pub(super) fn load(executable: &Path) -> Result<Python> {
    let py = Python::new(&shared_library(executable)?, executable)?;
    validate_prefix(&py, &py.module("sys")?, executable)?;
    Ok(py)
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

/// Locate the Keeper interpreter's library after verifying its version against the linked runtime.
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
    let keeper = get("py_version_short")
        .filter(|version| {
            version.split_once('.').is_some_and(|(major, minor)| {
                [major, minor]
                    .iter()
                    .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
            })
        })
        .ok_or("Keeper Python did not report a valid major.minor version")?;
    let linked = linked_version()?;
    if linked != keeper {
        return Err(format!(
            "python_version_mismatch linked={linked} keeper={keeper}"
        ));
    }
    let directory = get("LIBDIR").ok_or("Keeper Python has no library directory")?;
    let name = get("INSTSONAME")
        .or_else(|| get("LDLIBRARY"))
        .ok_or("Keeper Python has no shared library")?;
    Ok(Path::new(directory).join(name))
}

/// Read the runtime already linked by PyO3 without initializing an interpreter.
fn linked_version() -> Result<String> {
    // Py_GetVersion is valid before initialization and returns a static version string.
    let version = unsafe { CStr::from_ptr(pyo3::ffi::Py_GetVersion()) }
        .to_str()
        .map_err(|_| "invalid linked Python version")?;
    version
        .match_indices('.')
        .nth(1)
        .map(|(end, _)| version[..end].to_owned())
        .ok_or_else(|| "invalid linked Python version".into())
}
