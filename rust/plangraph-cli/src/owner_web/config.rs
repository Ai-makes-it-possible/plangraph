//! `owner-web.toml`, the settings of the service.
use super::store;
use crate::site::config::{expand, SiteConfig};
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
    /// The effective role, with the old owner-web key accepted for migration.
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
    /// Validate owner-web and site settings, then read the private token file.
    pub fn load(path: &Path, home: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|_| "cannot read owner-web.toml")?;
        let mut config: Self = toml::from_str(&text)
            .map_err(|error| format!("owner-web.toml: {}", error.message()))?;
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
        if let Some(role) = SiteConfig::load(home)?.oversight.overseer_role {
            config.overseer_role = role;
        }
        config.token_file = expand(home, &config.token_file.to_string_lossy());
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
            return invalid("token_file");
        }
        Ok(config)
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

/// Owner-web uses the site destination when both the shared and legacy settings exist.
#[cfg(test)]
#[test]
fn configured_site_role_wins_over_the_legacy_owner_role() {
    use std::{fs, io::Write, os::unix::fs::OpenOptionsExt};

    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let owner = home.join("owner-web.toml");
    fs::write(
        &owner,
        r#"
owner_login = "fixture"
origin = "https://example.test"
socket = "~/owner.sock"
proxy_uid = 0
keeper_url = "http://keeper.invalid"
token_file = "~/fixture-token"
start_order = ["demo"]
default_receiver = "fixture"
overseer_role = "previous"
"#,
    )
    .unwrap();
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(home.join("fixture-token"))
        .unwrap()
        .write_all(b"fixture")
        .unwrap();
    assert_eq!(
        Config::load(&owner, home).unwrap().overseer_role,
        "previous"
    );
    let dir = home.join(".config/plangraph");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("site.toml"),
        "[oversight]\noverseer_role = \"lead\"\n",
    )
    .unwrap();
    assert_eq!(Config::load(&owner, home).unwrap().overseer_role, "lead");

    let site = dir.join("site.toml");
    fs::write(&site, "[oversight]\noverseer_role = \"bad role\"\n").unwrap();
    assert_eq!(
        Config::load(&owner, home).err().as_deref(),
        Some("site config invalid: oversight.overseer_role")
    );
    fs::remove_file(&site).unwrap();
    fs::create_dir(&site).unwrap();
    assert_eq!(
        Config::load(&owner, home).err().as_deref(),
        Some("site config unreadable")
    );
}
