//! `owner-web.toml`, the settings of the service.
use super::store;
use crate::site::config::expand;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// It holds no secret; `token_file` names the principal's token.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub owner_login: String,
    /// Scheme and host of the page; requests must name exactly this host and origin.
    pub origin: String,
    pub socket: PathBuf,
    /// The user id of the sidecar's worker process, the only peer of the socket.
    pub proxy_uid: u32,
    pub keeper_url: String,
    pub token_file: PathBuf,
    pub start_order: Vec<String>,
    /// Keeper principal that receives the answers of a project.
    #[serde(default)]
    pub receivers: BTreeMap<String, String>,
    pub default_receiver: String,
    /// The sign-out address of the login proxy, for "Change user".
    pub sign_out_url: Option<String>,
    /// Logins that read, with the projects given to each.
    #[serde(default)]
    pub readers: BTreeMap<String, Vec<String>>,
    /// The pass folder of this computer's sessions; `owner serve` names one where none is set.
    pub pass_dir: Option<PathBuf>,
    /// The role that is told of an answer that reaches no asker.
    #[serde(default = "overseer")]
    pub overseer_role: String,
    #[serde(skip)]
    pub(super) token: String,
}

/// The overseer's role where the file names none.
fn overseer() -> String {
    "overseer".into()
}

impl Config {
    /// The installed settings path for owner serve and setup check.
    pub(super) fn settings_path(home: &Path, env: &BTreeMap<String, String>) -> PathBuf {
        crate::paths::config_from_env(home, env).join("owner-web.toml")
    }

    /// Read and check the file and the token file it names. No refusal shows the token.
    pub fn load(path: &Path, home: &Path) -> Result<Self, String> {
        Self::load_with_diagnostics(path, home, true)
    }

    /// Read the installed settings for setup with value-free diagnostics.
    pub(super) fn load_for_setup(home: &Path) -> Result<Self, String> {
        let env = crate::env::configured_process()?;
        Self::load_with_diagnostics(&Self::settings_path(home, &env), home, false)
    }

    /// Validate once, keeping detailed file diagnostics for owner serve.
    fn load_with_diagnostics(path: &Path, home: &Path, detailed: bool) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|_| "cannot read owner-web.toml")?;
        let mut config: Self = toml::from_str(&text).map_err(|error| {
            if detailed {
                format!("owner-web.toml: {}", error.message())
            } else {
                "owner-web.toml cannot be parsed".into()
            }
        })?;
        let invalid = |field: &str| Err(format!("owner-web.toml: {field} is not usable"));
        if let Err(field) = config.check_rights() {
            return invalid(field);
        }
        let authority = config.authority();
        if authority.is_empty()
            || !authority
                .bytes()
                .all(|b| b.is_ascii_graphic() && !b"/?#@".contains(&b))
        {
            return invalid("origin");
        }
        if !config.keeper_url.starts_with("http://") && !config.keeper_url.starts_with("https://") {
            return invalid("keeper_url");
        }
        config.socket = expand(home, &config.socket.to_string_lossy());
        if !config.socket.is_absolute() {
            return invalid("socket");
        }
        if store::check_order(&config.start_order).is_err() {
            return invalid("start_order");
        }
        let default = std::iter::once(&config.default_receiver);
        if !(config.receivers.values().chain(default)).all(|name| is_principal(name)) {
            return invalid("receivers");
        }
        if let Some(folder) = &mut config.pass_dir {
            *folder = expand(home, &folder.to_string_lossy());
            if !folder.is_absolute() {
                return invalid("pass_dir");
            }
        }
        if !pg_worker_core::turn_budget::safe_name(&config.overseer_role) {
            return invalid("overseer_role");
        }
        config.token_file = expand(home, &config.token_file.to_string_lossy());
        let unread = "cannot read the token file of owner-web.toml";
        let file = std::fs::metadata(&config.token_file).map_err(|_| unread)?;
        // SAFETY: getuid cannot fail and has no preconditions.
        if !is_private(file.mode(), file.uid(), unsafe { libc::getuid() }) {
            let name = if detailed {
                config.token_file.display().to_string()
            } else {
                "of owner-web.toml".into()
            };
            return Err(format!(
                "the token file {name} must belong to the user of the service, with mode 0600"
            ));
        }
        config.token = std::fs::read_to_string(&config.token_file)
            .map(|token| token.trim().to_owned())
            .map_err(|_| unread)?;
        if config.token.is_empty() {
            return invalid("token_file");
        }
        Ok(config)
    }

    /// Require the proxy peer to run as a different user from the service.
    pub(super) fn check_proxy_uid(&self) -> Result<(), String> {
        // SAFETY: getuid cannot fail and has no preconditions.
        if self.proxy_uid == unsafe { libc::getuid() } {
            return Err("proxy_uid is the user of this service; name the user of the proxy".into());
        }
        Ok(())
    }

    /// The `Host` header of the page: the origin without its scheme.
    pub(super) fn authority(&self) -> &str {
        self.origin
            .strip_prefix("https://")
            .or_else(|| self.origin.strip_prefix("http://"))
            .unwrap_or_default()
    }

    /// The principal that receives the answers of the project of a key.
    pub(super) fn receiver(&self, key: &str) -> &str {
        key.split_once(':')
            .and_then(|(project, _)| self.receivers.get(project))
            .unwrap_or(&self.default_receiver)
    }
}

/// A secret file belongs to this user and is closed to all others.
fn is_private(mode: u32, owner: u32, user: u32) -> bool {
    owner == user && mode & 0o077 == 0
}

/// The keeper's form of a message recipient.
fn is_principal(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        && !name.starts_with(['.', '-'])
        && !name.ends_with(['.', '-'])
        && name != "bus-ack"
}

#[cfg(test)]
mod tests {
    use super::is_private;

    #[test]
    fn a_token_file_of_another_user_is_not_private() {
        assert!(is_private(0o100600, 1000, 1000));
        assert!(is_private(0o100400, 1000, 1000));
        assert!(!is_private(0o100600, 0, 1000));
        assert!(!is_private(0o100640, 1000, 1000));
        assert!(!is_private(0o100602, 1000, 1000));
    }
}
