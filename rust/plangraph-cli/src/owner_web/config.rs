//! `owner-web.toml`, the settings of the service.
use super::store;
use crate::site::config::expand;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io;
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
    /// The former custom pass folder when its legacy ledger has no handoff record.
    pub(super) previous_pass_dir: Option<PathBuf>,
    /// The role that is told of an answer that reaches no asker.
    #[serde(default = "overseer")]
    pub overseer_role: String,
    #[serde(skip)]
    pub(super) token: String,
    /// First delivery cutoff, kept independently of the configured pass folder.
    #[serde(skip)]
    pub(super) notice_cutoff: PathBuf,
    #[serde(skip)]
    pub(super) default_pass_dir: PathBuf,
}

/// Missing input and settings that could not be read or accepted.
#[derive(Debug)]
pub(super) enum SettingsError {
    Missing,
    Refused(String),
}

impl SettingsError {
    /// Report the refusal without exposing configured values.
    pub(super) fn message(self) -> String {
        match self {
            Self::Missing => "owner-web.toml is missing".into(),
            Self::Refused(message) => message,
        }
    }
}

/// The overseer's role where the file names none.
fn overseer() -> String {
    "overseer".into()
}

impl Config {
    /// Resolve the settings override or installed settings from the merged environment.
    pub(super) fn settings_path(home: &Path, env: &BTreeMap<String, String>) -> PathBuf {
        env.get("PLANGRAPH_OWNER_WEB_CONFIG")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| crate::paths::config_from_env(home, env).join("owner-web.toml"))
    }

    /// Read and check the file and the token file it names. No refusal shows the token.
    pub fn load(path: &Path, home: &Path) -> Result<Self, String> {
        let mut config = Self::read_settings(path, home).map_err(SettingsError::message)?;
        let unread = "cannot read the token file of owner-web.toml";
        let file = std::fs::metadata(&config.token_file).map_err(|_| unread)?;
        // SAFETY: getuid cannot fail and has no preconditions.
        if !is_private(file.mode(), file.uid(), unsafe { libc::getuid() }) {
            return Err(format!(
                "the token file {} must belong to the user of the service, with mode 0600",
                config.token_file.display()
            ));
        }
        config.token = std::fs::read_to_string(&config.token_file)
            .map(|token| token.trim().to_owned())
            .map_err(|_| unread)?;
        if config.token.is_empty() {
            return Err(invalid("token_file"));
        }
        Ok(config)
    }

    /// Parse and validate the settings of the service, using its own environment.
    pub(super) fn read_settings(path: &Path, home: &Path) -> Result<Self, SettingsError> {
        Self::read_settings_in(path, home, &crate::env::process_unicode())
    }

    /// Parse and validate the settings without opening the service token, resolving the state
    /// directory from the given environment.
    pub(super) fn read_settings_in(
        path: &Path,
        home: &Path,
        env: &BTreeMap<String, String>,
    ) -> Result<Self, SettingsError> {
        let text = std::fs::read_to_string(path).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                SettingsError::Missing
            } else {
                SettingsError::Refused("cannot read owner-web.toml".into())
            }
        })?;
        let mut config = Self::parse(&text, home).map_err(SettingsError::Refused)?;
        let path = std::path::absolute(path)
            .map_err(|_| SettingsError::Refused("cannot resolve owner-web.toml".into()))?;
        let key = Sha256::digest(path.as_os_str().as_encoded_bytes());
        config.notice_cutoff =
            crate::paths::state_from_env(home, env).join(format!("owner-web-since-{key:x}.json"));
        config.default_pass_dir = crate::pass::default_folder_in(home, env);
        Ok(config)
    }

    /// Validate the fields shared by the owner service and its setup check.
    fn parse(text: &str, home: &Path) -> Result<Self, String> {
        let mut config: Self =
            toml::from_str(text).map_err(|_| "owner-web.toml cannot be parsed")?;
        if let Err(field) = config.check_rights() {
            return Err(invalid(field));
        }
        let authority = config.authority();
        if authority.is_empty()
            || !authority
                .bytes()
                .all(|b| b.is_ascii_graphic() && !b"/?#@".contains(&b))
        {
            return Err(invalid("origin"));
        }
        if !config.keeper_url.starts_with("http://") && !config.keeper_url.starts_with("https://") {
            return Err(invalid("keeper_url"));
        }
        config.socket = expand(home, &config.socket.to_string_lossy());
        if !config.socket.is_absolute() {
            return Err(invalid("socket"));
        }
        if store::check_order(&config.start_order).is_err() {
            return Err(invalid("start_order"));
        }
        let default = std::iter::once(&config.default_receiver);
        if !(config.receivers.values().chain(default)).all(|name| is_principal(name)) {
            return Err(invalid("receivers"));
        }
        for (field, folder) in [
            ("pass_dir", &mut config.pass_dir),
            ("previous_pass_dir", &mut config.previous_pass_dir),
        ] {
            if let Some(folder) = folder {
                *folder = expand(home, &folder.to_string_lossy());
                if !folder.is_absolute() {
                    return Err(invalid(field));
                }
            }
        }
        if !pg_worker_core::turn_budget::safe_name(&config.overseer_role) {
            return Err(invalid("overseer_role"));
        }
        config.token_file = expand(home, &config.token_file.to_string_lossy());
        Ok(config)
    }

    /// Use the same default folder for the service and for setup check.
    pub(super) fn notice_folder(&self, home: &Path) -> PathBuf {
        self.pass_dir
            .clone()
            .unwrap_or_else(|| crate::pass::default_folder(home))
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

/// An invalid setting is named without printing any of its contents.
fn invalid(field: &str) -> String {
    format!("owner-web.toml: {field} is not usable")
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
