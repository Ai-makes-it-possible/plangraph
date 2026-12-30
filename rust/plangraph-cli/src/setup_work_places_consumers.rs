//! Setup's view of the settings read by the shipped units and interactive builds.
use super::{paths::same_directory, read_optional, KEYS, SWEEP_ROOTS};
use crate::{
    deploy_manifest::scan::environment_files,
    site::config::{self, expand, WorkPlaces},
};
use pg_worker_core::{
    cargo_build_target::{BUILD_MOUNTS, BUILD_SELECTION},
    cargo_cache::require_writer_target,
    host_profile::{home_form, HostProfile, Selection, BUILD_POLICY},
    host_projection::config_dir_with_xdg,
    hosts::{HostRegistry, Role},
    work_disks::{worktree_root, WORKTREE_MOUNTS},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsString,
    fs,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub(super) const NATIVE: &str = "pg-spawnd-serve";
pub(super) const RELEASE: &str = "plangraph-host-sync";
pub(super) const EXPLICIT_TARGET: &str = "CARGO_TARGET_DIR";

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
    pub selection: Selection,
}

/// Read the local seat roots and the profile's build mounts, which override the file layers.
pub(super) fn host_places(home: &Path, consumer: &Consumer) -> io::Result<HostPlaces> {
    let xdg = consumer.value("XDG_CONFIG_HOME");
    let path = config_dir_with_xdg(home, xdg.as_deref()).join("hosts.json");
    let mut places = HostPlaces {
        build_mounts: consumer
            .value(BUILD_MOUNTS)
            .filter(|value| !value.is_empty()),
        ..HostPlaces::default()
    };
    let mut policy = consumer
        .value(BUILD_POLICY)
        .filter(|value| !value.is_empty());
    if let Some(registry) = local_registry(&path)? {
        let host = registry.self_host();
        places.managed_roots.extend(
            host.repos
                .values()
                .map(|repo| registry_path(home, &repo.worktrees_root)),
        );
        places.requires_mounts = host.roles.contains(&Role::Implement);
        if let Some(mounts) = host.env.get(BUILD_MOUNTS).filter(|value| !value.is_empty()) {
            let mounts = env::join_paths(
                env::split_paths(mounts).map(|path| registry_path(home, &path.to_string_lossy())),
            )
            .map_err(io::Error::other)?;
            if places.build_mounts.as_ref() != Some(&mounts) {
                policy = None;
            }
            places.build_mounts = Some(mounts);
            if let Some(value) = host.env.get(BUILD_POLICY) {
                policy = Some(value.into());
            }
        }
        if let Some(repo) = host.repo("plangraph") {
            let path = HostProfile::path_in(&registry_path(home, &repo.root), &host.id);
            if path.try_exists()? {
                let profile = HostProfile::load(&path).map_err(io::Error::other)?;
                if profile.host != host.id {
                    return Err(io::Error::other("host profile identity mismatch"));
                }
                let generated = profile.env(&home.to_string_lossy(), 0, &|_| None);
                if let Some(mounts) = generated.get(BUILD_MOUNTS) {
                    places.build_mounts = Some(mounts.into());
                    policy = generated.get(BUILD_POLICY).map(Into::into);
                }
                if let Some(mounts) = generated.get(WORKTREE_MOUNTS) {
                    places
                        .managed_roots
                        .extend(env::split_paths(mounts).map(|mount| worktree_root(&mount)));
                }
            }
        }
    }
    places.selection = static_selection(
        policy.as_deref(),
        consumer.value(BUILD_SELECTION).as_deref(),
        places.build_mounts.as_deref(),
    )?;
    Ok(places)
}

/// Load the same optional local registry that Cargo uses to select a profile.
fn local_registry(path: &Path) -> io::Result<Option<HostRegistry>> {
    match fs::read_to_string(path) {
        Ok(text) => HostRegistry::from_json_str(&text)
            .map(Some)
            .map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Interpret placement order without consulting live headroom or moving a round-robin cursor.
fn static_selection(
    policy: Option<&std::ffi::OsStr>,
    legacy: Option<&std::ffi::OsStr>,
    mounts: Option<&std::ffi::OsStr>,
) -> io::Result<Selection> {
    let Some(policy) = policy else {
        return Ok(match legacy.and_then(std::ffi::OsStr::to_str) {
            Some("ordered") => Selection::Ordered,
            Some("pinned") => Selection::Pinned,
            _ => Selection::MostFree,
        });
    };
    let invalid = || io::Error::other("invalid generated build policy");
    let mut fields = policy.to_str().ok_or_else(invalid)?.split(':');
    let name = fields.next().ok_or_else(invalid)?;
    let selection =
        serde_json::from_value(serde_json::Value::String(name.into())).map_err(|_| invalid())?;
    let count = mounts.map_or(0, |mounts| {
        env::split_paths(mounts).collect::<BTreeSet<_>>().len()
    });
    let floors = fields
        .map(|value| {
            value
                .parse::<u64>()
                .ok()
                .and_then(|gb| gb.checked_mul(1 << 30))
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(invalid)?;
    if count == 0 || count != floors.len() {
        return Err(invalid());
    }
    Ok(selection)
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
                        || matches!(
                            key,
                            BUILD_MOUNTS
                                | BUILD_POLICY
                                | BUILD_SELECTION
                                | WORKTREE_MOUNTS
                                | EXPLICIT_TARGET
                                | "XDG_CONFIG_HOME"
                        )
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
            NATIVE,
            include_str!("../../../deploy/systemd/pg-spawnd-serve.service"),
            true,
        ),
        (
            RELEASE,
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
        let mut configured = true;
        for (file, optional) in environment_files(unit) {
            let path = config.join(file);
            if name == RELEASE && !optional {
                configured &= path.try_exists().map_err(|_| file.to_owned())?;
            }
            if file == "hand-writer-reaper.env" {
                values.extend(saved.clone());
            } else {
                values.extend(relevant(&path).map_err(|_| file.to_owned())?);
            }
        }
        consumers.push(Consumer {
            name,
            values,
            builds: builds && configured,
            interactive: false,
        });
    }
    Ok(consumers)
}

/// Check host-sync's explicit Cargo target against a possible release placement.
pub(super) fn check_release_target(
    home: &Path,
    consumer: &Consumer,
    primary: &Path,
) -> Result<(), &'static str> {
    let configured = consumer
        .value(EXPLICIT_TARGET)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or("release-cargo-target-missing")?;
    let xdg = consumer.value("XDG_CONFIG_HOME");
    let config = config_dir_with_xdg(home, xdg.as_deref()).join("host-sync.json");
    let text = super::read_optional(&config).map_err(|_| "invalid-release-build-config")?;
    let checkout = if text.is_empty() {
        None
    } else {
        let policy: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| "invalid-release-build-config")?;
        Some(
            policy["repo"]
                .as_str()
                .map(PathBuf::from)
                .filter(|repo| repo.is_absolute())
                .ok_or("invalid-release-build-config")?,
        )
    };
    let explicit = if configured.is_absolute() {
        configured
    } else {
        checkout
            .as_ref()
            .ok_or("release-cargo-target-unresolved")?
            .join("rust")
            .join(configured)
    };
    let explicit =
        resolve_release_target(&explicit).map_err(|_| "release-cargo-target-unresolved")?;
    if let Some(checkout) = checkout {
        return require_writer_target(&checkout, Some(explicit.as_os_str()), primary)
            .map(drop)
            .map_err(|_| "release-cargo-target-differs");
    }
    if same_directory(&explicit, primary) && (!explicit.exists() || explicit.is_dir()) {
        Ok(())
    } else {
        Err("release-cargo-target-differs")
    }
}

/// Resolve existing ancestors before interpreting a parent component, as the release builder does.
fn resolve_release_target(path: &Path) -> std::io::Result<PathBuf> {
    use std::path::Component;
    let mut resolved = PathBuf::new();
    for part in path.components() {
        if part == Component::ParentDir {
            resolved.pop();
        } else {
            resolved.push(part);
            if resolved.is_absolute() && resolved.try_exists()? {
                resolved = resolved.canonicalize()?;
            }
        }
    }
    Ok(resolved)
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
            || matches!(name, "\"work_places" | "'work_places")
            || name
                .strip_prefix("work_places")
                .is_some_and(|rest| rest.starts_with([' ', '\t', '.']));
    }
    line.split_once('=')
        .is_some_and(|(key, _)| work_places(&format!("{key}=0")))
}
