//! Resolve site-owned host profiles without writing identity or mount paths into Git.
use super::{expand_home, plain_path, HostProfile};
use std::{
    env, io,
    path::{Path, PathBuf},
};

/// Accept a registry-safe profile stem, including dotted inventory host ids.
pub(super) fn valid_host(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && id.len() <= 32
        && !id.ends_with('.')
        && !id.contains("..")
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.'))
}

impl HostProfile {
    /// Resolve the host's private configuration directory under XDG or its home.
    pub fn config_directory(home: &Path) -> PathBuf {
        env::var_os("XDG_CONFIG_HOME")
            .filter(|root| !root.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("plangraph")
    }

    /// Load the private profile first, falling back to the checkout profile if absent.
    pub fn for_site(config: &Path, checkout: &Path, host: &str) -> Result<Option<Self>, String> {
        if !valid_host(host) {
            return Err("host profile: invalid registry id".into());
        }
        let filename = format!("{host}.toml");
        for path in [
            config.join("hosts").join(filename),
            Self::path_in(checkout, host),
        ] {
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(format!(
                        "host profile {} unreadable: {}",
                        path.display(),
                        error.kind()
                    ))
                }
            };
            let profile = Self::parse(&text)?;
            if profile.host != host {
                return Err("host profile id differs from registry self".into());
            }
            return Ok(Some(profile));
        }
        Ok(None)
    }

    /// Resolve the profile's Codex tool directory against the receiving host's home.
    pub fn readiness_codex_bin(&self, home: &str) -> Result<Option<PathBuf>, String> {
        self.codex_bin_dir.as_deref().map(|value| {
            let path = PathBuf::from(expand_home(value, home));
            if !plain_path(value) || !path.is_absolute() || value.chars().any(char::is_control) {
                return Err("host profile: codex_bin_dir must be a plain absolute or home-relative directory".into());
            }
            Ok(path)
        }).transpose()
    }
}
