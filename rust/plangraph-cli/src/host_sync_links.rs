//! Install the fleet tool links; the released `handoff-check` replaces the data checkout's copy.
use super::{dir_on_path, is_executable, release, resolve_bin_dir, resolve_on_path, Env, Options};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) const CHECKER: &str = "handoff-check";

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// The `handoff-check` a release installed: a regular executable, never a link.
pub(super) fn native_checker(env: &Env) -> Option<PathBuf> {
    let path = release::binary_dir(env.home.as_deref()?).join(release::executable(CHECKER));
    let regular = fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file());
    (regular && is_executable(&path)).then_some(path)
}

/// The first checker on PATH, under the name this system gives the released program.
fn first_checker(env: &Env) -> Option<PathBuf> {
    std::env::split_paths(env.path.as_deref()?)
        .filter(|dir| !dir.as_os_str().is_empty())
        .flat_map(|dir| [dir.join(release::executable(CHECKER)), dir.join(CHECKER)])
        .find(|candidate| is_executable(candidate))
}

/// Whether both paths resolve, to one file.
fn same_file(one: &Path, other: &Path) -> bool {
    matches!((fs::canonicalize(one), fs::canonicalize(other)), (Ok(a), Ok(b)) if a == b)
}

/// Whether `path` links to the checker a data checkout carried.
fn is_legacy_link(path: &Path) -> bool {
    fs::read_link(path).is_ok_and(|to| to.ends_with(Path::new("router/bin").join(CHECKER)))
}

/// Make the name on PATH run `native`: keep it, replace a legacy link, or report what hides it.
pub(super) fn sync_native(native: &Path, options: &Options, env: &Env) -> Result<String, String> {
    let link = match first_checker(env) {
        Some(found) if same_file(&found, native) => {
            return Ok(format!("OK {CHECKER}: {}", found.display()));
        }
        Some(found) if is_legacy_link(&found) => found,
        Some(found) => {
            return Err(format!(
                "{} comes before the installed {} on PATH and is not a legacy link",
                found.display(),
                native.display()
            ));
        }
        None => {
            let dir = resolve_bin_dir(options, env)?;
            if !dir_on_path(&dir, env.path.as_deref()) {
                return Err(format!(
                    "missing from PATH; target bin dir {} is not on PATH",
                    dir.display()
                ));
            }
            fs::create_dir_all(&dir)
                .map_err(|e| format!("cannot create bin dir {}: {e}", dir.display()))?;
            let link = dir.join(release::executable(CHECKER));
            ensure_link_slot_safe(&link)?;
            link
        }
    };
    atomic_symlink(native, &link, CHECKER)?;
    Ok(format!(
        "LINKED {CHECKER}: {} -> {}",
        link.display(),
        native.display()
    ))
}

/// Link a fleet tool of the data checkout into the bin directory and prove it resolves.
pub(super) fn link_and_verify(
    tool: &str,
    data_dir: &Path,
    bin_dir: &Path,
    path_env: Option<&OsStr>,
) -> Result<String, String> {
    let src = data_dir.join("router/bin").join(tool);
    if !is_executable(&src) {
        return Err(format!(
            "source executable missing or not executable at {}",
            src.display()
        ));
    }
    let abs_src = std::path::absolute(&src)
        .map_err(|e| format!("cannot resolve source path {}: {e}", src.display()))?;
    fs::create_dir_all(bin_dir)
        .map_err(|e| format!("cannot create bin dir {}: {e}", bin_dir.display()))?;
    let dst = bin_dir.join(tool);
    ensure_link_slot_safe(&dst)?;
    atomic_symlink(&abs_src, &dst, tool)?;
    if resolve_on_path(tool, path_env).is_none() {
        return Err(format!(
            "linked at {} but still does not resolve on PATH",
            dst.display()
        ));
    }
    Ok(format!(
        "LINKED {tool}: {} -> {}",
        dst.display(),
        abs_src.display()
    ))
}

/// Accept only an empty or dangling destination.
fn ensure_link_slot_safe(dst: &Path) -> Result<(), String> {
    match fs::symlink_metadata(dst) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        // Replace broken symlinks left behind by retired checkouts.
        Ok(meta) if meta.file_type().is_symlink() && fs::metadata(dst).is_err() => Ok(()),
        Ok(_) => Err(format!(
            "destination {} exists and is not a dangling symlink",
            dst.display()
        )),
        Err(e) => Err(format!("cannot inspect {}: {e}", dst.display())),
    }
}

/// Replace `dst` with a symlink to `src` in one rename.
fn atomic_symlink(src: &Path, dst: &Path, tool: &str) -> Result<(), String> {
    let parent = dst
        .parent()
        .ok_or_else(|| format!("missing parent for {}", dst.display()))?;
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".host-sync.{tool}.{}.{seq}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    create_symlink(src, &tmp)
        .map_err(|e| format!("cannot create symlink {}: {e}", dst.display()))?;
    if let Err(e) = fs::rename(&tmp, dst) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("cannot install symlink {}: {e}", dst.display()));
    }
    Ok(())
}

#[cfg(unix)]
/// Create a file symlink.
pub(super) fn create_symlink(src: &Path, dst: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(src, dst)
}

#[cfg(windows)]
/// Create a file symlink.
pub(super) fn create_symlink(src: &Path, dst: &Path) -> io::Result<()> {
    std::os::windows::fs::symlink_file(src, dst)
}
