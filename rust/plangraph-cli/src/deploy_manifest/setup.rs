//! Typed requirements and applicability for components of the installed setup command.
use super::{on_roles, Manifest, ALL, ROLES};
use pg_worker_core::hosts::{HostEntry, Os};
use serde::Deserialize;
use std::collections::BTreeSet;

#[cfg(unix)]
use pg_keeper_backup::copy::DIR_SETTING;
#[cfg(not(unix))]
const DIR_SETTING: &str = "PG_KEEPER_BACKUP_DIR";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupComponent {
    pub name: String,
    selector: Selector,
    pub kind: SetupKind,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Selector {
    platform: Os,
    #[serde(default)]
    hosts: Vec<String>,
    #[serde(default)]
    roles: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SetupKind {
    Package { packages: Vec<Package> },
    SitePresence { requirements: Vec<SiteRequirement> },
    Directory { setting: String },
    FleetSeries,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub name: String,
    pub executable: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum SiteRequirement {
    #[serde(rename = "land_app.issuer")]
    LandAppIssuer,
    #[serde(rename = "land_app.key_file")]
    LandAppKeyFile,
}

impl SiteRequirement {
    /// The logical requirement name, safe to use in a report.
    pub fn name(self) -> &'static str {
        match self {
            Self::LandAppIssuer => "land_app.issuer",
            Self::LandAppKeyFile => "land_app.key_file",
        }
    }
}

impl SetupComponent {
    /// Match the local platform and a role, registry ID or configured directory setting.
    pub fn applies(&self, host: &HostEntry, roles: &BTreeSet<String>) -> bool {
        self.selector.platform == host.os
            && (self.selector.hosts.contains(&host.id)
                || on_roles(&self.selector.roles, roles)
                || matches!(&self.kind, SetupKind::Directory { setting }
                    if host.env.contains_key(setting)))
    }
}

impl Manifest {
    /// Find a declared setup component by exact name.
    pub fn setup_component(&self, name: &str) -> Option<&SetupComponent> {
        self.setup_component.iter().find(|entry| entry.name == name)
    }
}

/// Require a unique component ID, a nonempty selector and named requirements only.
pub(super) fn validate(entries: &[SetupComponent]) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for entry in entries {
        let name = &entry.name;
        if name == "one-time"
            || name.len() > 64
            || !name.split('-').all(|part| letter_led(part, b""))
        {
            return Err("invalid setup component name".into());
        }
        if !seen.insert(name) {
            return Err(format!("duplicate setup component {name}"));
        }
        if !entry.selector.valid() {
            return Err(format!("setup component {name}: invalid selector"));
        }
        if !entry.kind.valid()
            || (matches!(entry.kind, SetupKind::FleetSeries) && name != "pg-fleet-series")
        {
            return Err(format!("setup component {name}: invalid requirements"));
        }
    }
    Ok(())
}

impl Selector {
    /// Refuse ambiguous or unsafe selectors before touching the local host.
    fn valid(&self) -> bool {
        let hosts = &self.hosts;
        let roles = &self.roles;
        !(hosts.is_empty() && roles.is_empty())
            && hosts
                .iter()
                .all(|id| id.len() <= 32 && letter_led(id, b"-"))
            && roles
                .iter()
                .all(|role| role == ALL || ROLES.contains(&role.as_str()))
            && (!roles.iter().any(|role| role == ALL) || (roles.len() == 1 && hosts.is_empty()))
            && distinct(hosts)
            && distinct(roles)
    }
}

impl SetupKind {
    /// Validate the identifiers accepted by each typed probe.
    fn valid(&self) -> bool {
        match self {
            Self::Package { packages } => {
                let mut names = BTreeSet::new();
                !packages.is_empty()
                    && packages.iter().all(|package| {
                        let name = &package.name;
                        name.as_bytes()
                            .first()
                            .is_some_and(u8::is_ascii_alphanumeric)
                            && name.len() <= 64
                            && name.bytes().all(|b| lower_alnum(b) || b"+.-".contains(&b))
                            && package
                                .executable
                                .as_deref()
                                .is_none_or(|name| name.len() <= 64 && letter_led(name, b"+.-_"))
                            && names.insert(name)
                    })
            }
            Self::SitePresence { requirements } => {
                !requirements.is_empty() && distinct(requirements)
            }
            Self::Directory { setting } => setting == DIR_SETTING,
            Self::FleetSeries => true,
        }
    }
}

/// Check that a declaration lists each requirement or selector once.
fn distinct<T: Ord>(values: &[T]) -> bool {
    values.iter().collect::<BTreeSet<_>>().len() == values.len()
}

/// A lower-case token starting with a letter, with explicit extra separators.
fn letter_led(value: &str, extras: &[u8]) -> bool {
    value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value.bytes().all(|b| lower_alnum(b) || extras.contains(&b))
}

/// Identifiers use the same ASCII letter and digit range on every platform.
fn lower_alnum(byte: u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit()
}
