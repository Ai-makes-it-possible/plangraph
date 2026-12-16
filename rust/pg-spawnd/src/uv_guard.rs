//! Protect Windows virtual environments from Linux uv processes in WSL.
use std::{
    ffi::OsString,
    fs, io,
    path::{Component, Path, PathBuf},
    process::Command,
};

pub const PROJECT_ENV: &str = "UV_PROJECT_ENVIRONMENT";
const ENV_REFUSAL: &str = "uv_windows_project_environment";
const VENV_REFUSAL: &str = "uv_windows_venv_home";

/// Identify a WSL Windows drive prefix from path components.
fn windows_mount(path: &Path) -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    let mut parts = path.components();
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(Component::RootDir), Some(Component::Normal(mnt)), Some(Component::Normal(drive)))
            if mnt == "mnt" && drive.as_encoded_bytes().len() == 1
                && drive.as_encoded_bytes()[0].is_ascii_alphabetic()
    )
}

/// Resolve existing prefixes before checking where uv will write.
fn resolved(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    let prefix = path.ancestors().find(|p| fs::symlink_metadata(p).is_ok())?;
    Some(
        prefix
            .canonicalize()
            .ok()?
            .join(path.strip_prefix(prefix).ok()?),
    )
}

/// Find the containing checkout for a launch from a subdirectory.
fn checkout(cwd: &Path) -> &Path {
    cwd.ancestors()
        .take_while(|path| windows_mount(path))
        .find(|path| path.join(".git").exists())
        .unwrap_or(cwd)
}

/// Give Windows checkouts an absolute project environment on the Linux side.
pub fn project_environment(cwd: &Path, home: &Path) -> Result<Option<PathBuf>, &'static str> {
    let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    if !windows_mount(&cwd) {
        return Ok(None);
    }
    let repo = checkout(&cwd).file_name().ok_or(ENV_REFUSAL)?;
    let env = home.join(".cache/uv-envs").join(repo);
    let env = resolved(&env)
        .filter(|path| !windows_mount(path))
        .ok_or(ENV_REFUSAL)?;
    Ok(Some(env))
}

/// Recognize an absolute Windows drive path or UNC path.
fn windows_home(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.starts_with(b"\\\\") && bytes.len() > 2
        || matches!(bytes, [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
}

/// Read pyvenv.cfg before uv can create or replace a Windows environment.
fn check_windows_checkout(root: &Path, env: Option<&Path>) -> Result<(), &'static str> {
    let config = root.join(".venv/pyvenv.cfg");
    match fs::read_to_string(config) {
        Ok(contents)
            if contents.lines().find_map(|line| {
                let (key, value) = line.split_once('=')?;
                (key.trim() == "home").then(|| windows_home(value.trim()))
            }) == Some(true) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        _ => return Err(VENV_REFUSAL),
    }

    env.and_then(resolved)
        .filter(|path| !path.starts_with(root) && !windows_mount(path))
        .ok_or(ENV_REFUSAL)
        .map(|_| ())
}

/// Refuse uv only for a protected checkout whose configuration would be unsafe.
pub fn guard(cwd: &Path, env: Option<&Path>) -> Result<(), &'static str> {
    let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    if !windows_mount(&cwd) {
        return Ok(());
    }
    check_windows_checkout(checkout(&cwd), env)
}

/// Validate the launch directory and any project or directory explicitly selected by uv.
fn guard_args_with_project(
    cwd: &Path,
    env: Option<&Path>,
    args: &[OsString],
    default_directory: Option<&Path>,
    default_project: Option<&Path>,
) -> Result<(), &'static str> {
    let mut directory = default_directory;
    let mut project = default_project;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if arg == "--directory" {
            directory = args.next().map(Path::new);
        } else if arg == "--project" {
            project = args.next().map(Path::new);
        } else if let Some(arg) = arg.to_str() {
            if let Some(path) = arg.strip_prefix("--directory=") {
                directory = Some(Path::new(path));
            } else if let Some(path) = arg.strip_prefix("--project=") {
                project = Some(Path::new(path));
            }
        }
    }
    let directory = directory.map_or_else(|| cwd.to_path_buf(), |dir| cwd.join(dir));
    guard(&directory, env)?;
    if let Some(project) = project {
        guard(&directory.join(project), env)?;
    }
    Ok(())
}

/// Run the uv executable after validating its checkout and environment.
pub fn run(args: Vec<OsString>) -> i32 {
    let result = (|| -> io::Result<_> {
        let cwd = std::env::current_dir()?;
        let target = std::env::var_os(PROJECT_ENV).map(PathBuf::from);
        let directory = std::env::var_os("UV_WORKING_DIR")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        let project = std::env::var_os("UV_PROJECT")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        guard_args_with_project(
            &cwd,
            target.as_deref(),
            &args,
            directory.as_deref(),
            project.as_deref(),
        )
        .map_err(io::Error::other)?;
        Command::new("uv").args(args).status()
    })();
    match result {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            eprintln!("uv-guard: {error}");
            2
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "uv_guard_tests.rs"]
mod tests;
