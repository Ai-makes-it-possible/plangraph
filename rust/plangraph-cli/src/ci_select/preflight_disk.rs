//! Runtime disk refusals at the native compiler admission boundary.
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

use pg_worker_core::{
    cargo_build_target::Placement, cargo_pool::cap_bytes_from, disk_runtime::disk_usage,
};

use super::preflight_session::Environment;

const GIB: u64 = 1 << 30;

/// Check the admitted mount, disk floor and configured cache cap.
pub(super) fn check(root: &Path, pin: &Placement, env: &Environment) -> Result<(), String> {
    if pin.mount.is_some() {
        pin.revalidate().map_err(|error| error.to_string())?;
    }
    measure(root, &pin.primary, env)
        .map_err(|_| "disk_low: runtime measurement or configuration unavailable".to_owned())?
}

/// Measure configured storage before or after Cargo changes the cache.
fn measure(root: &Path, target: &Path, env: &Environment) -> io::Result<Result<(), String>> {
    let extra = worktree_root(root, env)?;
    let free = std::iter::once(root)
        .chain(std::iter::once(target))
        .chain(extra.as_deref())
        .try_fold(u64::MAX, |free, path| {
            free_bytes(path).map(|bytes| bytes.min(free))
        })?;
    if free < 2 * GIB {
        return Ok(Err(format!(
            "disk_low: free {:.2} GB, stop 2 GB",
            free as f64 / GIB as f64
        )));
    }
    let config = env
        .get("XDG_CONFIG_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| home(env).map(|home| home.join(".config")));
    let file_cap =
        config.and_then(|path| fs::read_to_string(path.join("plangraph/cargo-target-cap-gb")).ok());
    let cap = cap_bytes_from(
        env.get("PLANGRAPH_CARGO_TARGET_CAP_GB").map(String::as_str),
        file_cap.as_deref(),
    );
    let bytes = cache_bytes(target)?;
    if bytes >= cap {
        return Ok(Err(format!(
            "cargo_target_cap: measured {:.2} GB in {}, cap {} GB",
            bytes as f64 / GIB as f64,
            target.display(),
            cap as f64 / GIB as f64
        )));
    }
    Ok(Ok(()))
}

/// Resolve the configured worktree root from the existing JSON or TOML settings.
fn worktree_root(root: &Path, env: &Environment) -> io::Result<Option<PathBuf>> {
    let Some(path) = env
        .get("PLANGRAPH_SETTINGS")
        .filter(|path| !path.is_empty())
    else {
        return Ok(None);
    };
    let path = root.join(path);
    let text = fs::read_to_string(&path)?;
    let data: serde_json::Value = if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    {
        serde_json::from_str(&text).map_err(io::Error::other)?
    } else {
        serde_json::to_value(toml::from_str::<toml::Table>(&text).map_err(io::Error::other)?)
            .map_err(io::Error::other)?
    };
    if !data.is_object() {
        return Err(io::Error::other("expected settings table"));
    }
    match data.get("worktree_root") {
        None => Ok(None),
        Some(serde_json::Value::String(path)) if path.is_empty() => Ok(None),
        Some(serde_json::Value::String(path)) => expand_home(path, env).map(Some),
        Some(_) => Err(io::Error::other("worktree_root must be a path string")),
    }
}

fn home(env: &Environment) -> Option<&Path> {
    let keys = if cfg!(windows) {
        ["USERPROFILE", "HOME"]
    } else {
        ["HOME", "USERPROFILE"]
    };
    keys.into_iter().find_map(|key| {
        env.get(key)
            .filter(|value| !value.is_empty())
            .map(Path::new)
    })
}

fn expand_home(path: &str, env: &Environment) -> io::Result<PathBuf> {
    let path = Path::new(path);
    match path.strip_prefix("~") {
        Ok(relative) => home(env)
            .map(|home| {
                if relative.as_os_str().is_empty() {
                    home.to_owned()
                } else {
                    home.join(relative)
                }
            })
            .ok_or_else(|| io::Error::other("worktree_root home unavailable")),
        Err(_) => Ok(path.to_owned()),
    }
}

/// Sample the nearest existing ancestor when Cargo has yet to create the target.
fn free_bytes(path: &Path) -> io::Result<u64> {
    let path = std::path::absolute(path)?;
    for ancestor in path.ancestors() {
        match disk_usage(ancestor) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            result => return result,
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

/// Account for allocated regular-file blocks once without following directory links.
fn cache_bytes(root: &Path) -> io::Result<u64> {
    let mut files = vec![root.to_owned()];
    let mut seen = HashSet::<(u64, u64)>::new();
    let mut bytes = 0u64;
    while let Some(path) = files.pop() {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if metadata.is_dir() {
            match fs::read_dir(path) {
                Ok(entries) => {
                    for entry in entries {
                        files.push(entry?.path());
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
        } else if metadata.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if metadata.nlink() <= 1
                    || metadata.ino() == 0
                    || seen.insert((metadata.dev(), metadata.ino()))
                {
                    bytes = bytes.saturating_add(metadata.blocks().saturating_mul(512));
                }
            }
            #[cfg(not(unix))]
            {
                let _ = &mut seen;
                bytes = bytes.saturating_add(metadata.len());
            }
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_worktree_path_expands_bare_home_and_profile_relative_paths() {
        let home = tempfile::tempdir().unwrap();
        let env = Environment::from([(
            "USERPROFILE".to_owned(),
            home.path().to_string_lossy().into_owned(),
        )]);
        assert_eq!(expand_home("~", &env).unwrap(), home.path());
        assert_eq!(
            expand_home("~/work", &env).unwrap(),
            home.path().join("work")
        );
        #[cfg(windows)]
        assert_eq!(
            expand_home(r"~\work", &env).unwrap(),
            home.path().join("work")
        );
        assert!(expand_home("~/work", &Environment::new()).is_err());
    }
}
