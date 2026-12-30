//! Setup's view of the settings read by the shipped units and interactive builds.
use super::{read_optional, KEYS, SWEEP_ROOTS};
use crate::{
    deploy_manifest::scan::environment_files,
    site::config::{self, expand, WorkPlaces},
};
use pg_worker_core::{
    cargo_build_target::BUILD_MOUNTS,
    host_profile::{home_form, HostProfile},
    host_projection::config_dir_with_xdg,
    hosts::{HostRegistry, Role},
    work_disks::WORKTREE_MOUNTS,
};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub(super) struct Consumer {
    pub name: &'static str,
    pub values: BTreeMap<String, String>,
    pub builds: bool,
    interactive: bool,
}

impl Consumer {
    /// Read the unit's file layers or the interactive process overrides.
    pub fn value(&self, key: &str) -> Option<OsString> {
        self.interactive
            .then(|| env::var_os(key))
            .flatten()
            .or_else(|| self.values.get(key).map(OsString::from))
    }
}

#[derive(Default)]
pub(super) struct HostPlaces {
    pub managed_roots: Vec<PathBuf>,
    pub build_mounts: Option<OsString>,
    pub requires_mounts: bool,
}

/// Read the local seat roots and the profile's build mounts, which override the file layers.
pub(super) fn host_places(home: &Path, consumer: &Consumer) -> io::Result<HostPlaces> {
    let xdg = consumer.value("XDG_CONFIG_HOME");
    let path = config_dir_with_xdg(home, xdg.as_deref()).join("hosts.json");
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(HostPlaces::default()),
        Err(error) => return Err(error),
    };
    let registry = HostRegistry::from_json_str(&text).map_err(io::Error::other)?;
    let host = registry.self_host();
    let mut places = HostPlaces {
        managed_roots: host
            .repos
            .values()
            .map(|repo| registry_path(home, &repo.worktrees_root))
            .collect(),
        build_mounts: host
            .env
            .get(BUILD_MOUNTS)
            .filter(|value| !value.is_empty())
            .map(|value| {
                env::join_paths(
                    env::split_paths(value)
                        .map(|path| registry_path(home, &path.to_string_lossy())),
                )
            })
            .transpose()
            .map_err(io::Error::other)?,
        requires_mounts: host.roles.contains(&Role::Implement),
    };
    if let Some(repo) = host.repo("plangraph") {
        let path = HostProfile::path_in(&registry_path(home, &repo.root), &host.id);
        if path.try_exists()? {
            let profile = HostProfile::load(&path).map_err(io::Error::other)?;
            if profile.host != host.id {
                return Err(io::Error::other("host profile identity mismatch"));
            }
            if let Some(mounts) = profile
                .env(&home.to_string_lossy(), 0, &|_| None)
                .remove(BUILD_MOUNTS)
            {
                places.build_mounts = Some(mounts.into());
            }
        }
    }
    Ok(places)
}

/// Expand the registry path forms used by host profiles.
fn registry_path(home: &Path, value: &str) -> PathBuf {
    let value = home_form(value);
    value
        .strip_prefix("$HOME/")
        .map_or_else(|| expand(home, &value), |path| home.join(path))
}

/// Follow the shipped unit file order and the interactive build reader's fallback.
pub(super) fn consumer_settings(
    home: &Path,
    saved: &BTreeMap<String, String>,
) -> Result<Vec<Consumer>, String> {
    let relevant = |path: &Path| {
        let text = read_optional(path)?;
        text.lines()
            .filter(|line| {
                line.split_once('=').is_some_and(|(key, _)| {
                    let key = key.trim();
                    KEYS.contains(&key)
                        || SWEEP_ROOTS.contains(&key)
                        || matches!(key, BUILD_MOUNTS | WORKTREE_MOUNTS | "XDG_CONFIG_HOME")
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
    let mut consumers = vec![Consumer {
        name: super::BUILD,
        values: cli,
        builds: true,
        interactive: true,
    }];
    for (name, unit, builds) in [
        (
            "pg-spawnd-serve",
            include_str!("../../../deploy/systemd/pg-spawnd-serve.service"),
            true,
        ),
        (
            "plangraph-host-sync",
            include_str!("../../../deploy/systemd/plangraph-host-sync.service"),
            true,
        ),
        (
            "pg-worktree-sweep",
            include_str!("../../../deploy/systemd/pg-worktree-sweep.service"),
            false,
        ),
        (
            "pg-disk-hygiene",
            include_str!("../../../deploy/systemd/pg-disk-hygiene.service"),
            false,
        ),
        (
            "pg-disk-pressure",
            include_str!("../../../deploy/systemd/pg-disk-pressure.service"),
            false,
        ),
    ] {
        let mut values = BTreeMap::new();
        for (file, _) in environment_files(unit) {
            if file == "hand-writer-reaper.env" {
                values.extend(saved.clone());
            } else {
                values.extend(relevant(&config.join(file)).map_err(|_| file.to_owned())?);
            }
        }
        consumers.push(Consumer {
            name,
            values,
            builds,
            interactive: false,
        });
    }
    Ok(consumers)
}

/// Read only the work-place declaration, keeping unrelated site sections outside this check.
pub(super) fn site_places(home: &Path, selected: bool) -> Result<Option<WorkPlaces>, ()> {
    let defaults = || Ok(selected.then(WorkPlaces::default));
    let path = config::path(home);
    let mut file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&path)
    {
        Ok(file) => file,
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && fs::symlink_metadata(&path)
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound) =>
        {
            return defaults()
        }
        Err(_) => return Err(()),
    };
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return Err(());
    }
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(|_| ())?;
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
    if let Some(header) = line.trim_start().strip_prefix('[') {
        let name = header
            .trim_start_matches('[')
            .split(['#', ']'])
            .next()
            .unwrap_or("")
            .trim();
        return work_places(&format!("[{name}]"))
            || name
                .strip_prefix("work_places")
                .is_some_and(|rest| rest.starts_with([' ', '\t', '.']));
    }
    line.split_once('=')
        .is_some_and(|(key, _)| work_places(&format!("{key}=0")))
}
