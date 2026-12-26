//! Site inputs and owner holds for user units in the pinned release.
use super::{unit_files::unit_destination, units::query};
use crate::deploy_manifest::{live, scan, ConfigProbe, UnitEntry};
use crate::land::deploy_host::Sys;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

pub(super) const MISSING_INPUTS: &str = "missing site inputs";
pub(super) const INVALID_HOLD_STATE: &str = "invalid host-sync hold state";

/// Identify a reason that prevents unit activation on this host.
pub(super) fn withheld(reason: &str) -> bool {
    matches!(reason, live::OWNER_HOLD | MASKED)
        || reason.starts_with(MISSING_INPUTS)
        || reason.starts_with(INVALID_HOLD_STATE)
}

/// Return the unit to disarm for an explicit owner marker.
pub(super) fn hold_marker(
    entry: &UnitEntry,
    home: &Path,
    unit: &str,
) -> io::Result<Option<String>> {
    let marker = entry
        .hold_file
        .as_ref()
        .map(|name| entry_exists(&home.join(".config/plangraph").join(name)))
        .transpose()?
        .unwrap_or(false);
    Ok(marker.then(|| timer(entry).unwrap_or(unit).to_owned()))
}

/// Count the marker directory entry even when its link target is absent.
pub(crate) fn entry_exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) const MASKED: &str = "masked";

pub(super) struct TimerState {
    pub(super) present: bool,
    pub(super) enabled: String,
}

impl TimerState {
    /// Recognize both persistent and runtime masks.
    pub(super) fn masked(&self) -> bool {
        matches!(self.enabled.as_str(), MASKED | "masked-runtime")
    }
}

/// Observe the user timer and preserve an explicit mask even without a manager response.
pub(super) fn timer_state(dir: &Path, sys: &dyn Sys, name: &str) -> io::Result<TimerState> {
    let path = dir.join(name);
    let metadata = unit_destination(&path)?;
    let masked = metadata.as_ref().is_some_and(fs::Metadata::is_symlink)
        && fs::read_link(path)? == Path::new("/dev/null");
    let enabled = if masked {
        MASKED.into()
    } else {
        query(sys, &["is-enabled", name])?.1.trim().to_owned()
    };
    let present = metadata.is_some()
        || (enabled == "disabled"
            && !query(sys, &["show", "--property=FragmentPath", "--value", name])?
                .1
                .trim()
                .is_empty());
    Ok(TimerState { present, enabled })
}

/// Keep the enablement that host sync suspended independently of release rollback.
pub(crate) fn hold_state(home: &Path, name: &str) -> PathBuf {
    super::state_path(home).join("unit-holds").join(name)
}

/// Read a durable enablement disposition left by host sync.
pub(super) fn resume_mode(home: &Path, name: &str) -> io::Result<Option<bool>> {
    let path = hold_state(home, name);
    crate::atomic::regular(&path)?;
    match fs::read_to_string(path) {
        Ok(mode) if mode == "enabled-runtime" => Ok(Some(true)),
        Ok(mode) if mode == "enabled" => Ok(Some(false)),
        Ok(_) => Err(io::Error::other(format!("{INVALID_HOLD_STATE} for {name}"))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Select the timer associated with the family's service.
pub(super) fn timer(entry: &UnitEntry) -> Option<&str> {
    entry
        .files
        .iter()
        .find(|name| name.ends_with(".timer"))
        .map(String::as_str)
}

/// Name unavailable files and incomplete site configuration without exposing values.
pub(super) fn missing(
    entry: &UnitEntry,
    home: &Path,
    members: &BTreeMap<&str, Vec<u8>>,
    generated: &[&str],
) -> Vec<String> {
    let mut optional = BTreeMap::new();
    for bytes in members.values() {
        if let Ok(text) = std::str::from_utf8(bytes) {
            for (name, is_optional) in scan::environment_files(text) {
                optional
                    .entry(name)
                    .and_modify(|prior| *prior &= is_optional)
                    .or_insert(is_optional);
            }
        }
    }
    let mut absent: Vec<_> = entry
        .env_files
        .iter()
        .chain(&entry.config_files)
        .filter(|names| {
            !names.split('|').any(|name| {
                let path = resolve(home, name);
                generated.contains(&name)
                    || optional.get(name) == Some(&true)
                    || (usable(&path)
                        && (name != "throughput.env"
                            || !matches!(
                                entry.name.as_str(),
                                "pg-throughput" | "pg-throughput-ready" | "pg-five-numbers"
                            )
                            || crate::host_sync::unit_env::telemetry::repository_configured(&path)))
            })
        })
        .cloned()
        .collect();
    if matches!(entry.config_probe, Some(ConfigProbe::OmnigraphSnapshot)) && absent.is_empty() {
        absent.extend(
            og_memory::transport_config::missing_snapshot_inputs(&home.join(".config/plangraph"))
                .into_iter()
                .map(str::to_owned),
        );
    }
    absent
}

/// Match the shipped user units' path expansion.
fn resolve(home: &Path, name: &str) -> PathBuf {
    if let Some(path) = name.strip_prefix("%h/") {
        home.join(path)
    } else if Path::new(name).is_absolute() {
        PathBuf::from(name)
    } else {
        home.join(".config/plangraph").join(name)
    }
}

/// Require a readable file and avoid opening a directory or special file.
fn usable(path: &Path) -> bool {
    path.is_file() && fs::File::open(path).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Readiness can use a generated collector file, but an existing one must name a repository.
    #[test]
    fn readiness_requires_a_configured_or_generated_repository() {
        let manifest = crate::deploy_manifest::Manifest::parse(include_str!(
            "../../../../deploy/manifest.toml"
        ))
        .unwrap();
        let entry = manifest
            .unit
            .iter()
            .find(|unit| unit.name == "pg-throughput-ready")
            .unwrap();
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config/plangraph");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("plangraph.env"), "").unwrap();
        fs::write(
            config.join("throughput.env"),
            "# missing repository
",
        )
        .unwrap();
        assert_eq!(
            missing(entry, home.path(), &BTreeMap::new(), &[]),
            ["throughput.env"]
        );
        assert!(missing(entry, home.path(), &BTreeMap::new(), &["throughput.env"]).is_empty());
    }
}
