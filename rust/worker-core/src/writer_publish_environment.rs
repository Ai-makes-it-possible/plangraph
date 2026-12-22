//! Resolve protected publication commands and site scrub inputs in their original context.
use super::publication_git;
use crate::host_command;
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

/// Resolve Python before changing directories, using the installed pre-push preference.
pub fn python_interpreter(repository: &Path, path: Option<&OsStr>) -> Result<PathBuf, String> {
    for name in [".venv/bin/python", ".venv/Scripts/python.exe"] {
        let candidate = repository.join(name);
        if executable_file(&candidate) {
            return Ok(candidate);
        }
    }
    if let Some(value) = std::env::var_os("PREFLIGHT_PYTHON").filter(|value| !value.is_empty()) {
        let candidate = crate::cargo_cache::expand_path_home(Path::new(&value), || {
            std::env::home_dir().ok_or_else(|| io::Error::other("home directory is unavailable"))
        })
        .map_err(|error| format!("cannot expand PREFLIGHT_PYTHON: {error}"))?;
        let candidate = repository.join(candidate);
        return executable_file(&candidate)
            .then_some(candidate)
            .ok_or("configured gate Python is unavailable".into());
    }
    let paths = path
        .map(OsStr::to_owned)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_else(|| {
            if cfg!(windows) {
                OsString::new()
            } else {
                OsString::from("/usr/bin:/bin")
            }
        });
    let python = if cfg!(windows) {
        "python.exe"
    } else {
        "python3"
    };
    std::env::split_paths(&paths)
        .map(|entry| repository.join(entry).join(python))
        .find(|candidate| executable_file(candidate))
        .ok_or("gate Python is unavailable".into())
}

/// Keep remote transports intact and anchor local origins in the source checkout.
pub(super) fn protected_origin(repository: &Path, origin: &str) -> io::Result<PathBuf> {
    let local = if let Some(local) = origin.strip_prefix("file:") {
        if local.starts_with("//") {
            return Ok(origin.into());
        }
        local
    } else {
        // A colon before any slash signals Git's remote transport syntax.
        if !Path::new(origin).is_absolute()
            && origin
                .split_once(':')
                .is_some_and(|(host, _)| !host.contains(['/', '\\']))
        {
            return Ok(origin.into());
        }
        origin
    };
    let path = crate::cargo_cache::expand_path_home(Path::new(local), || {
        std::env::home_dir().ok_or_else(|| io::Error::other("home directory is unavailable"))
    })?;
    Ok(std::path::absolute(repository)?.join(path))
}

/// Ignore regular files that cannot be run when searching PATH.
fn executable_file(path: &Path) -> bool {
    path.is_file() && crate::env_check::is_executable(path)
}

/// Disable Python ambient imports and Git replacement objects in protected subprocesses.
pub(super) fn protected_python(cwd: &Path, python: &Path) -> Command {
    let mut command = Command::new(python);
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(key);
        }
    }
    command
        .current_dir(cwd)
        .args(["-E", "-s", "-B"])
        .env_remove("PG_POLICY_BIN")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_OPTIONAL_LOCKS", "0");
    command
}

/// Honor only repository-local boolean configuration for the actual remote.
pub(super) fn private_remote(repository: &Path, remote: &str) -> Result<bool, String> {
    let output = host_command::capture_with_environment(
        publication_git(repository).args([
            "config",
            "--local",
            "--bool",
            "--get",
            &format!("remote.{remote}.plangraph-private"),
        ]),
        Duration::from_secs(10),
    )
    .map_err(|_| "cannot read remote scrub policy")?;
    match (output.status.code(), output.stdout.as_slice()) {
        (Some(0), b"true\n") => Ok(true),
        (Some(0), b"false\n") | (Some(1), b"") => Ok(false),
        _ => Err("invalid remote scrub policy".into()),
    }
}

/// Resolve private lists relative to the original checkout and ensure they are readable.
pub(super) fn scrub_words(
    repository: &Path,
    private: bool,
) -> Result<(Option<PathBuf>, bool), String> {
    let explicit = std::env::var_os("PLANGRAPH_SCRUB_WORDS");
    let (path, is_explicit) = match explicit {
        Some(path) if path.is_empty() => {
            return Err("public scrub: empty private word list path".into())
        }
        Some(path) => (repository.join(path), true),
        None if private => return Ok((None, false)),
        None => {
            let path = default_scrub_words(std::env::home_dir().as_deref())
                .ok_or("public scrub: cannot resolve the default private word list")?;
            (path, false)
        }
    };
    let metadata = match fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if !is_explicit && error.kind() == io::ErrorKind::NotFound => {
            return Ok((None, false))
        }
        Err(_) => return Err("public scrub: private word list is inaccessible".into()),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode();
        if mode & 0o444 == 0 || (!is_explicit && mode & 0o077 != 0) {
            return Err("public scrub: default private word list requires chmod 600".into());
        }
    }
    if !metadata.is_file() || fs::File::open(&path).is_err() {
        return Err("public scrub: private word list is inaccessible".into());
    }
    Ok((Some(path), is_explicit))
}

/// Locate the default vocabulary for a host, honoring its XDG config directory.
pub fn default_scrub_words(home: Option<&Path>) -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty());
    if home.is_none() && xdg.is_none() {
        return None;
    }
    Some(
        crate::host_projection::config_dir_with_xdg(
            home.unwrap_or_else(|| Path::new("")),
            xdg.as_deref(),
        )
        .join("scrub-words.txt"),
    )
}

/// Require a readable regular policy file.
pub(super) fn require_file(path: &Path) -> io::Result<()> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::other("policy input is not a file"));
    }
    fs::File::open(path).map(drop)
}
