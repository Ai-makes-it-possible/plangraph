//! Project site-approved work directories into the environment shared by writers and cleanup.
use super::{apply, Entry, Mode};
use crate::site::config::{expand, SiteConfig, WorkPlaces};
use std::{
    env,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

pub(super) const COMPONENT: &str = "work-places";
const SETTINGS: &str = ".config/plangraph/hand-writer-reaper.env";
const CLONES: &str = "PLANGRAPH_HAND_WRITER_ROOT";
const BUILD: &str = "PLANGRAPH_CARGO_TARGET_DIR";
const CLEANER: &str = "PLANGRAPH_HAND_WRITER_ROOTS";

/// Apply configured site roots, or report each unset or unusable setting on this computer.
pub(super) fn run(home: &Path, mode: Mode, selected: bool) -> (i32, Vec<String>) {
    let host = env::var("PLANGRAPH_HOST_NAME")
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(pg_worker_core::cargo_pool::host_name);
    let mut rows = Vec::new();
    let report = |rows: &mut Vec<String>, key: &str, status: &str| {
        rows.push(format!("{COMPONENT} host={host} {key} {status}"));
    };
    let site = match SiteConfig::load(home) {
        Ok(site) => site,
        Err(_) => {
            report(&mut rows, "site", "invalid-site-config");
            return (1, rows);
        }
    };
    let places = match site.work_places {
        Some(places) => places,
        None if selected => WorkPlaces::default(),
        None => return (0, rows),
    };
    let blocked = match forbidden_mounts(home, &places) {
        Ok(blocked) => blocked,
        Err(status) => {
            report(&mut rows, "must_not_grow", status);
            return (1, rows);
        }
    };
    let settings = match read_settings(&home.join(SETTINGS)) {
        Ok(settings) => settings,
        Err(()) => {
            report(&mut rows, SETTINGS, "unreadable-settings");
            return (2, rows);
        }
    };
    let mut defaults = String::new();
    let mut code = 0;
    let mut safe = true;
    for (key, configured) in [
        (CLONES, &places.hand_writer_root),
        (BUILD, &places.build_root),
        (CLEANER, &places.hand_writer_root),
    ] {
        let expected = configured
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or("missing-site-value")
            .and_then(|value| {
                let path = expand(home, value);
                let path = directory(&path, &blocked)?;
                if key == CLEANER {
                    cleaner_directory(&path)?;
                }
                path.to_str()
                    .filter(|path| supported(path))
                    .map(str::to_owned)
                    .ok_or("unsupported-path")
            });
        let saved = settings.get(key).map(OsStr::new);
        let from_env = env::var_os(key);
        let mut kept = false;
        for value in [saved, from_env.as_deref()].into_iter().flatten() {
            if expected
                .as_ref()
                .is_ok_and(|expected| OsStr::new(expected) == value)
            {
                continue;
            }
            kept = true;
            let status = if key == CLEANER {
                env::split_paths(value).try_for_each(|path| {
                    directory(&path, &blocked)?;
                    cleaner_directory(&path)
                })
            } else {
                directory(Path::new(value), &blocked).map(drop)
            };
            report(&mut rows, key, status.err().unwrap_or("operator-value"));
            code = 1;
            safe &= status.is_ok();
        }
        if kept {
            report(&mut rows, key, "kept");
        }
        match expected {
            Err(status) => {
                report(&mut rows, key, status);
                code = 1;
                safe = false;
            }
            Ok(_) if kept => {}
            Ok(_) if saved.is_some() => report(&mut rows, key, "ok"),
            Ok(expected) => match mode {
                Mode::Check => {
                    report(&mut rows, key, "missing-setting");
                    code = 1;
                }
                _ => {
                    if mode == Mode::DryRun {
                        report(&mut rows, key, "would-add");
                    }
                    defaults.push_str(&format!("{key}={expected}\n"));
                }
            },
        }
    }
    if safe && mode == Mode::Apply && !defaults.is_empty() {
        let entry = Entry {
            platforms: Vec::new(),
            architectures: Vec::new(),
            explicit: false,
            component: COMPONENT.into(),
            target: SETTINGS.into(),
            format: "env".into(),
            content: defaults,
            artifact: None,
        };
        match apply(home, &home.join(SETTINGS), &entry, mode) {
            Ok(status) => report(&mut rows, SETTINGS, status),
            Err(_) => {
                report(&mut rows, SETTINGS, "write-failed");
                code = 2;
            }
        }
    }
    (code, rows)
}

/// Check both the named mount boundary and its resolved path so symlinks cannot bypass it.
fn forbidden_mounts(home: &Path, places: &WorkPlaces) -> Result<Vec<PathBuf>, &'static str> {
    let mut blocked = Vec::new();
    for mount in &places.must_not_grow {
        let path = expand(home, mount);
        if !path.is_absolute()
            || path
                .components()
                .any(|part| part == std::path::Component::ParentDir)
        {
            return Err("invalid-mount-path");
        }
        if let Ok(resolved) = path.canonicalize() {
            blocked.push(resolved);
        }
        blocked.push(path);
    }
    Ok(blocked)
}

/// Work places must already exist on an allowed drive.
fn directory(path: &Path, blocked: &[PathBuf]) -> Result<PathBuf, &'static str> {
    if !path.is_absolute() || path.parent().is_none() {
        return Err("invalid-directory");
    }
    if blocked.iter().any(|base| path.starts_with(base)) {
        return Err("must-not-grow");
    }
    let real = path.canonicalize().map_err(|_| "missing-directory")?;
    if blocked.iter().any(|base| real.starts_with(base)) {
        return Err("must-not-grow");
    }
    if !real.is_dir() {
        return Err("missing-directory");
    }
    Ok(real)
}

/// Check the same root contract as the reader that will use this setting.
fn cleaner_directory(path: &Path) -> Result<(), &'static str> {
    pg_worker_core::automatic_reap::validate_hand_writer_root(path)
        .map_err(|_| "invalid-cleaner-root")
}

/// The shared settings file uses literal paths and a colon-separated cleaner list.
fn supported(path: &str) -> bool {
    !path.contains([':', '\n', '\r', '\\', '\'', '"']) && path.trim_end() == path
}

/// Read the same literal assignments used by setup's atomic environment writer.
fn read_settings(path: &Path) -> Result<std::collections::BTreeMap<String, String>, ()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Default::default()),
        Ok(meta) if meta.is_file() => {}
        _ => return Err(()),
    }
    let text = fs::read_to_string(path).map_err(|_| ())?;
    crate::env::parse(&text).map_err(|_| ())
}
