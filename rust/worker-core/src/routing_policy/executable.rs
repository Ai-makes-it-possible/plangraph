//! Resolve and check the file the launcher will execute.

use super::{CandidateSkip, LegTransportFacts};
#[cfg(unix)]
use crate::env_check::can_execute;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// Resolve the program with the child launch environment and refuse a retired binding.
pub fn checked_launch_program(
    program: &OsStr,
    cwd: &Path,
    search_path: Option<&OsStr>,
) -> Result<Option<PathBuf>, CandidateSkip> {
    let skip = |name: &str| LegTransportFacts::new("", "", name, None, "", &[]).permanent_skip();
    let check = |path: &Path| {
        let name = path.file_name().and_then(OsStr::to_str);
        name.and_then(skip).map_or(Ok(()), Err)
    };
    check(Path::new(program))?;
    if let Some(refusal) = program.to_str().and_then(skip) {
        return Err(refusal);
    }
    let Some(found) = launch_executable(program, cwd, search_path) else {
        return Ok(None);
    };
    // A retired entry point may be a link in the middle of the chain, so each name is judged.
    let mut link = found.clone();
    for _ in 0..40 {
        check(&link)?;
        let Ok(target) = std::fs::read_link(&link) else {
            break;
        };
        link = link.with_file_name(target);
    }
    let Ok(target) = found.canonicalize() else {
        return Ok(None);
    };
    check(&target)?;
    // The found path keeps the name by which a multi-call program selects its tool.
    Ok(std::path::absolute(found).ok())
}

/// Check the executable returned by a renderer without constructing a child process.
pub fn executable_transport_skip(
    program: &OsStr,
    cwd: &Path,
    search_path: Option<&OsStr>,
) -> Option<CandidateSkip> {
    checked_launch_program(program, cwd, search_path).err()
}

#[cfg(unix)]
fn launch_executable(program: &OsStr, cwd: &Path, search_path: Option<&OsStr>) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    if program.as_bytes().contains(&b'/') {
        return Some(cwd.join(program)).filter(|file| can_execute(file));
    }
    let search_path = match search_path {
        Some(path) => path,
        None => default_exec_path()?,
    };
    std::env::split_paths(search_path)
        .map(|dir| cwd.join(dir).join(program))
        .find(|file| can_execute(file))
}

#[cfg(unix)]
fn default_exec_path() -> Option<&'static OsStr> {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt, sync::OnceLock};
    static DEFAULT: OnceLock<Option<OsString>> = OnceLock::new();
    DEFAULT
        .get_or_init(|| {
            // SAFETY: confstr first measures the platform path, then writes into the allocated buffer.
            let len = unsafe { libc::confstr(libc::_CS_PATH, std::ptr::null_mut(), 0) };
            if len == 0 {
                return None;
            }
            let mut bytes = vec![0_u8; len];
            // SAFETY: the buffer has len bytes and the function writes at most len bytes.
            let written = unsafe { libc::confstr(libc::_CS_PATH, bytes.as_mut_ptr().cast(), len) };
            (written == len).then(|| {
                bytes.pop();
                OsString::from_vec(bytes)
            })
        })
        .as_deref()
}

#[cfg(windows)]
fn launch_executable(program: &OsStr, cwd: &Path, search_path: Option<&OsStr>) -> Option<PathBuf> {
    use windows_sys::Win32::System::SystemInformation::{
        GetSystemDirectoryW, GetWindowsDirectoryW,
    };
    let parent = std::env::var_os("PATH");
    let mut image_dir = std::env::current_exe().ok();
    if let Some(dir) = image_dir.as_mut() {
        dir.pop();
    }
    let platform_dirs = [
        image_dir,
        windows_directory(GetSystemDirectoryW),
        windows_directory(GetWindowsDirectoryW),
    ];
    windows_executable(
        program,
        cwd,
        search_path,
        platform_dirs.into_iter().flatten(),
        parent.as_deref(),
    )
}

#[cfg(windows)]
fn windows_directory(read: unsafe extern "system" fn(*mut u16, u32) -> u32) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut buffer = vec![0; 32768];
    // SAFETY: the buffer has the supplied length in writable UTF-16 code units.
    let len = unsafe { read(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    (len > 0 && len < buffer.len()).then(|| std::ffi::OsString::from_wide(&buffer[..len]).into())
}

/// An explicit Windows child PATH takes precedence over the normal executable directories.
#[cfg(any(windows, test))]
fn windows_executable(
    program: &OsStr,
    cwd: &Path,
    child_path: Option<&OsStr>,
    platform_dirs: impl Iterator<Item = PathBuf>,
    parent_path: Option<&OsStr>,
) -> Option<PathBuf> {
    let path = Path::new(program);
    let name = if path.extension().is_none() {
        path.with_extension("exe")
    } else {
        path.into()
    };
    if path.components().count() != 1 || path.is_absolute() {
        let candidate = cwd.join(&name);
        return candidate.is_file().then_some(candidate);
    }
    child_path
        .into_iter()
        .flat_map(std::env::split_paths)
        .chain(platform_dirs)
        .chain(parent_path.into_iter().flat_map(std::env::split_paths))
        .map(|dir| cwd.join(dir).join(&name))
        .find(|candidate| candidate.is_file())
}

#[cfg(not(any(unix, windows)))]
fn launch_executable(program: &OsStr, cwd: &Path, _: Option<&OsStr>) -> Option<PathBuf> {
    Some(cwd.join(program))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_lookup_prefers_explicit_child_path_then_executable_and_system_dirs() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let fixture = |directory: &str| {
            let directory = path.join(directory);
            std::fs::create_dir(&directory).unwrap();
            let file = directory.join("client.exe");
            std::fs::write(&file, []).unwrap();
            file
        };
        let child = fixture("child");
        let app = fixture("app");
        let system = fixture("system");
        let parent = fixture("parent");
        let search = |child_path| {
            windows_executable(
                OsStr::new("client"),
                path,
                child_path,
                [path.join("app"), path.join("system")].into_iter(),
                Some(OsStr::new("parent")),
            )
        };
        assert_eq!(search(Some(OsStr::new("child"))), Some(child));
        assert_eq!(search(None), Some(app.clone()));
        std::fs::remove_file(app).unwrap();
        assert_eq!(search(None), Some(system.clone()));
        std::fs::remove_file(system).unwrap();
        assert_eq!(search(None), Some(parent));
    }
}
