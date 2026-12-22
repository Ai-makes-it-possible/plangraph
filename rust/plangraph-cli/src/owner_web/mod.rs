//! The owner's write path of the web interface: the service behind `/next/api/`.
//! Every write is a keeper message of the principal `owner-web`; reference: `docs/owner-web.md`.
mod serve;
mod store;

pub use serve::{bind, serve};
pub use store::body_bytes;

use crate::site::config::expand;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// `owner-web.toml`. It holds no secret; `token_file` names the principal's token.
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
    #[serde(skip)]
    token: String,
}

impl Config {
    /// Read and check the file and the token file it names. No refusal shows the token.
    pub fn load(path: &Path, home: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|_| "cannot read owner-web.toml")?;
        let mut config: Self = toml::from_str(&text)
            .map_err(|error| format!("owner-web.toml: {}", error.message()))?;
        let invalid = |field: &str| Err(format!("owner-web.toml: {field} is not usable"));
        if config.owner_login.is_empty()
            || !config.owner_login.bytes().all(|b| b.is_ascii_graphic())
        {
            return invalid("owner_login");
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
        config.token_file = expand(home, &config.token_file.to_string_lossy());
        config.token = std::fs::read_to_string(&config.token_file)
            .map(|token| token.trim().to_owned())
            .map_err(|_| "cannot read the token file of owner-web.toml")?;
        if config.token.is_empty() {
            return invalid("token_file");
        }
        Ok(config)
    }

    /// The `Host` header of the page: the origin without its scheme.
    fn authority(&self) -> &str {
        self.origin
            .strip_prefix("https://")
            .or_else(|| self.origin.strip_prefix("http://"))
            .unwrap_or_default()
    }

    fn receiver(&self, key: &str) -> &str {
        key.split_once(':')
            .and_then(|(project, _)| self.receivers.get(project))
            .unwrap_or(&self.default_receiver)
    }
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
