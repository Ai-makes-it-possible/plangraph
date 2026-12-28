//! Read the same live permission at selection and at the writer's start boundary.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// What the operator allows on this computer.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub live: bool,
    pub decision: Option<String>,
    pub starts_per_hour: usize,
    pub writers: usize,
    pub projects: Vec<String>,
}

impl Setting {
    /// Require an explicit local trial setting before starting a named pick.
    pub fn require_trial(home: &Path) -> Result<(), &'static str> {
        match Self::read(home) {
            Err("setting_off") => Ok(()),
            Err(reason) => Err(reason),
            Ok(_) => Err("setting_live"),
        }
    }

    /// Read the permission for real starts, or identify why this computer is held.
    pub fn read(home: &Path) -> Result<Self, &'static str> {
        let text = std::fs::read_to_string(home.join(".config/plangraph/feeder-live.toml"))
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => "no_setting",
                _ => "setting_unreadable",
            })?;
        let setting: Self = toml::from_str(&text).map_err(|_| "setting_invalid")?;
        if !setting.live {
            return Err("setting_off");
        }
        let named = setting
            .decision
            .as_deref()
            .and_then(|id| id.strip_prefix("D-"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if !named {
            return Err("no_decision");
        }
        Ok(setting)
    }
}
