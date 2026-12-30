//! Project site-approved work directories into the environment shared by writers and cleanup.
use super::{apply_checked, check_target, Entry, Mode};
use crate::site::config::{self, expand, WorkPlaces};
#[path = "setup_work_places_paths.rs"]
mod paths;
use paths::{check_boundary, check_build, cleaner_directory, cleaner_roots, legacy_target};
use pg_worker_core::work_disks::{self, WORKTREE_MOUNTS};
use std::{
    collections::{BTreeMap, BTreeSet},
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
const KEYS: [&str; 3] = [CLONES, BUILD, CLEANER];
const SWEEP_ROOTS: [&str; 4] = [
    "PG_WORKTREES",
    "PG_CLAUDE_WORKTREES",
    "PG_RUNS",
    "PG_RUN_WORKTREES",
];

type Report = (i32, Vec<String>);

pub(super) struct Pending {
    host: String,
    report: Report,
    settings: BTreeMap<String, String>,
    defaults: BTreeMap<&'static str, String>,
}

/// Apply, preview or inspect the explicitly selected component.
pub(super) fn run(home: &Path, mode: Mode) -> Report {
    prepare(home, mode, true).map_or_else(|report| report, |pending| finish(home, mode, pending))
}

/// Validate work places before the general setup dispatch can perform repairs.
pub(super) fn prepare(home: &Path, mode: Mode, selected: bool) -> Result<Option<Pending>, Report> {
    let host = env::var("PLANGRAPH_HOST_NAME")
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(pg_worker_core::cargo_pool::host_name);
    let mut rows = Vec::new();
    let report = |rows: &mut Vec<String>, key: &str, status: &str| {
        rows.push(format!("{COMPONENT} host={host} {key} {status}"));
    };
    let places = match site_places(home, selected) {
        Ok(Some(places)) => places,
        Ok(None) => return Ok(None),
        Err(()) => {
            report(&mut rows, "site", "invalid-site-config");
            return Err((1, rows));
        }
    };
    if check_target(home, &home.join(SETTINGS)).is_err() {
        report(&mut rows, SETTINGS, "invalid-settings-target");
        return Err((2, rows));
    }
    report(&mut rows, CLONES, "no-placement-reader");
    let blocked = match forbidden_mounts(home, &places) {
        Ok(blocked) => blocked,
        Err(status) => {
            report(&mut rows, "must_not_grow", status);
            return Err((1, rows));
        }
    };
    let settings = match read_settings(&home.join(SETTINGS)) {
        Ok(settings) => settings,
        Err(()) => {
            report(&mut rows, SETTINGS, "unreadable-settings");
            return Err((2, rows));
        }
    };
    let consumers = match consumer_settings(home, &settings) {
        Ok(settings) => settings,
        Err(file) => {
            report(&mut rows, &file, "unreadable-settings");
            return Err((2, rows));
        }
    };
    let mut defaults = BTreeMap::new();
    let managed = work_disks::configured_roots()
        .chain(
            consumers
                .iter()
                .filter_map(|values| values.get(WORKTREE_MOUNTS))
                .filter(|value| !value.is_empty())
                .flat_map(|value| {
                    env::split_paths(value).map(|mount| work_disks::worktree_root(&mount))
                }),
        )
        .chain(
            SWEEP_ROOTS
                .into_iter()
                .flat_map(|key| {
                    env::var_os(key).map(PathBuf::from).into_iter().chain(
                        consumers
                            .iter()
                            .filter_map(move |settings| settings.get(key).map(PathBuf::from)),
                    )
                })
                .filter(|path| path.is_absolute()),
        )
        .collect::<Vec<_>>();
    let mut wanted = BTreeMap::new();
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
                    cleaner_directory(&path, &managed)?;
                }
                path.to_str()
                    .filter(|path| supported(path))
                    .map(str::to_owned)
                    .ok_or("unsupported-path")
            });
        let saved = settings.get(key).map(OsStr::new);
        let from_env = env::var_os(key);
        let mut kept = false;
        let configured_values: BTreeSet<_> = consumers
            .iter()
            .filter_map(|settings| settings.get(key).map(OsStr::new))
            .chain(saved)
            .chain(from_env.as_deref())
            .collect();
        for value in configured_values {
            if expected
                .as_ref()
                .is_ok_and(|expected| OsStr::new(expected) == value)
            {
                continue;
            }
            kept = true;
            let status = match key {
                CLEANER => cleaner_roots(Some(value)).try_for_each(|path| {
                    cleaner_directory(&path, &managed)?;
                    check_boundary(&path, &blocked, false)
                }),
                BUILD => legacy_target(home, Some(value), &blocked).map(drop),
                _ => Ok(()),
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
            Ok(expected) => {
                wanted.insert(key, expected.clone());
                if !kept {
                    if saved.is_some() {
                        report(&mut rows, key, "ok");
                    } else {
                        if mode == Mode::Check {
                            report(&mut rows, key, "missing-setting");
                            code = 1;
                        }
                        defaults.insert(key, expected);
                    }
                }
            }
        }
    }
    if safe {
        if let Err(status) = check_build(home, &host, &consumers[0], &wanted, &defaults, &blocked) {
            report(&mut rows, BUILD, status);
            code = 1;
            safe = false;
        }
    }
    if !safe {
        return Err((code, rows));
    }
    Ok(Some(Pending {
        host,
        report: (code, rows),
        settings,
        defaults,
    }))
}

/// Publish validated additions and reject concurrent changes to the work-place assignments.
pub(super) fn finish(home: &Path, mode: Mode, pending: Option<Pending>) -> Report {
    let Some(Pending {
        host,
        report: (mut code, mut rows),
        settings,
        defaults,
    }) = pending
    else {
        return (0, Vec::new());
    };
    let mut report = |key: &str, status: &str| {
        rows.push(format!("{COMPONENT} host={host} {key} {status}"));
    };
    if mode == Mode::DryRun {
        for key in defaults.keys() {
            report(key, "would-add");
        }
    }
    if mode == Mode::Apply && (code == 0 || !defaults.is_empty()) {
        let entry = Entry {
            platforms: Vec::new(),
            architectures: Vec::new(),
            explicit: false,
            component: COMPONENT.into(),
            target: SETTINGS.into(),
            format: "env".into(),
            content: defaults
                .iter()
                .map(|(key, value)| format!("{key}={value}\n"))
                .collect(),
            artifact: None,
        };
        let compare = |current: &BTreeMap<String, String>| {
            KEYS.iter()
                .all(|key| {
                    let before = settings.get(*key);
                    let now = current.get(*key);
                    now == before || (before.is_none() && now == defaults.get(*key))
                })
                .then_some(())
                .ok_or_else(|| "settings-changed".into())
        };
        match apply_checked(home, &home.join(SETTINGS), &entry, mode, compare) {
            Ok(status) => report(SETTINGS, status),
            Err(status) if status == "settings-changed" => {
                report(SETTINGS, "settings-changed");
                code = 1;
            }
            Err(_) => {
                report(SETTINGS, "write-failed");
                code = 2;
            }
        }
    }
    (code, rows)
}

/// Read only the work-place declaration, keeping unrelated site sections outside this check.
fn site_places(home: &Path, selected: bool) -> Result<Option<WorkPlaces>, ()> {
    let defaults = || Ok(selected.then(WorkPlaces::default));
    let text = match fs::read_to_string(config::path(home)) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound || !selected => return defaults(),
        Err(_) => return Err(()),
    };
    match text.parse::<toml::Table>() {
        Ok(mut table) => match table.remove("work_places") {
            Some(value) => value.try_into().map(Some).map_err(|_| ()),
            None => defaults(),
        },
        Err(_) if !selected && !text.lines().any(declares_work_places) => Ok(None),
        Err(_) => Err(()),
    }
}

/// Recognize a work-place declaration when another line prevents parsing the whole document.
fn declares_work_places(line: &str) -> bool {
    let work_places = |text: &str| {
        text.parse::<toml::Table>()
            .is_ok_and(|table| table.contains_key("work_places"))
    };
    work_places(line)
        || line
            .split_once('=')
            .is_some_and(|(key, _)| work_places(&format!("{key}=0")))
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

/// The shared settings file uses literal paths and a colon-separated cleaner list.
fn supported(path: &str) -> bool {
    !path.contains([':', '\n', '\r', '\\', '\'', '"']) && path.trim_end() == path
}

/// Read the same literal assignments used by setup's atomic environment writer.
fn read_settings(path: &Path) -> Result<BTreeMap<String, String>, ()> {
    crate::env::parse(&read_optional(path)?).map_err(|_| ())
}

/// Read optional consumer settings from regular files only.
fn read_optional(path: &Path) -> Result<String, ()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Default::default()),
        Ok(meta) if meta.is_file() => {}
        _ => return Err(()),
    }
    fs::read_to_string(path).map_err(|_| ())
}

/// Follow the shipped unit file order and the interactive build reader's fallback.
fn consumer_settings(
    home: &Path,
    saved: &BTreeMap<String, String>,
) -> Result<Vec<BTreeMap<String, String>>, String> {
    use crate::deploy_manifest::scan::environment_files;

    let relevant = |path: &Path| {
        let text = read_optional(path)?;
        text.lines()
            .filter(|line| {
                line.split_once('=').is_some_and(|(key, _)| {
                    let key = key.trim();
                    KEYS.contains(&key) || key == WORKTREE_MOUNTS || SWEEP_ROOTS.contains(&key)
                })
            })
            .try_fold(BTreeMap::new(), |mut settings, line| {
                settings.extend(crate::env::parse(line).map_err(|_| ())?);
                Ok::<_, ()>(settings)
            })
    };
    let config = home.join(".config/plangraph");
    let cli_path = env::var_os("PLANGRAPH_ENV_FILE")
        .map_or_else(|| config.join("plangraph.env"), PathBuf::from);
    let mut cli = read_optional(&cli_path)
        .and_then(|text| crate::env::parse(&text).map_err(|_| ()))
        .map_err(|_| "plangraph.env".to_owned())?;
    cli.extend(saved.clone());
    let mut consumers = vec![cli];
    for unit in [
        include_str!("../../../deploy/systemd/pg-spawnd-serve.service"),
        include_str!("../../../deploy/systemd/plangraph-host-sync.service"),
        include_str!("../../../deploy/systemd/pg-worktree-sweep.service"),
        include_str!("../../../deploy/systemd/pg-disk-hygiene.service"),
        include_str!("../../../deploy/systemd/pg-disk-pressure.service"),
    ] {
        let mut effective = BTreeMap::new();
        for (file, _) in environment_files(unit) {
            if file == "hand-writer-reaper.env" {
                effective.extend(saved.clone());
            } else {
                effective.extend(relevant(&config.join(file)).map_err(|_| file.to_owned())?);
            }
        }
        consumers.push(effective);
    }
    Ok(consumers)
}
