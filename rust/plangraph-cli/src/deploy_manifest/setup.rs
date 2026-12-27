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
    Package {
        packages: Vec<Package>,
    },
    SitePresence {
        requirements: Vec<SiteRequirement>,
    },
    Directory {
        setting: String,
    },
    UserScopesContinue {},
    OpencodeMcpOff {},
    /// Operator input that needs root: earlyoom has to avoid the Keeper.
    EarlyoomAvoid {},
    Telemetry {},
    /// `unit` and `limit` are the defaults; the registry entry's settings win.
    UnitMemory {
        unit: String,
        limit: String,
    },
    /// A user unit family, and the units it replaces once its timer is active.
    UserUnits {
        family: String,
        replaces: Vec<String>,
    },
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
        self.applies_on(host.os, Some(&host.id), roles)
            || (self.selector.platform == host.os
                && matches!(&self.kind, SetupKind::Directory { setting }
                    if host.env.contains_key(setting)))
    }

    /// Match the deployment selector even on a host with no local registry entry.
    pub(crate) fn applies_on(&self, os: Os, id: Option<&str>, roles: &BTreeSet<String>) -> bool {
        self.selector.platform == os
            && (id.is_some_and(|id| self.selector.hosts.iter().any(|host| host == id))
                || on_roles(&self.selector.roles, roles))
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
        if !entry.kind.valid() {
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
            Self::UserScopesContinue {}
            | Self::OpencodeMcpOff {}
            | Self::EarlyoomAvoid {}
            | Self::Telemetry {} => true,
            Self::UnitMemory { unit, limit } => service_unit(unit) && memory_size(limit),
            Self::UserUnits { family, replaces } => {
                letter_led(family, b"-")
                    && distinct(replaces)
                    && replaces
                        .iter()
                        .all(|unit| unit_name(unit, ".timer") || unit_name(unit, ".service"))
            }
        }
    }
}

/// A plain unit file name of one type, without a path.
fn unit_name(value: &str, suffix: &str) -> bool {
    value.len() <= 128
        && value.strip_suffix(suffix).is_some_and(|stem| {
            stem.starts_with(|c: char| c.is_ascii_alphanumeric())
                && stem
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.@-".contains(&b))
        })
}

/// A service a drop-in may be written for.
pub(crate) fn service_unit(value: &str) -> bool {
    unit_name(value, ".service")
}

/// A systemd memory size: digits with an optional K, M, G or T.
pub(crate) fn memory_size(value: &str) -> bool {
    let digits = value.strip_suffix(['K', 'M', 'G', 'T']).unwrap_or(value);
    !digits.is_empty() && digits.len() <= 15 && digits.bytes().all(|b| b.is_ascii_digit())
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
