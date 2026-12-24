//! The host-local `health_provider` binding of `reliability.json`: which OmniRoute gateway
//! answers for which admitted leg. Whatever is absent or malformed binds nothing.

use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use url::{Host, Url};

/// The gateway whose missing fields come from the operator's usual endpoint and key file.
const DEFAULT: &str = "default";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Gateway {
    /// The health resource, not the base URL.
    pub url: String,
    /// The key file the binding names; `None` is this host's own, which `gateway_witness` finds.
    pub credential: Option<PathBuf>,
}

/// One leg sent to a gateway and the names OmniRoute uses for its limits.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    pub model: String,
    pub harness: String,
    pub gateway: String,
    pub breaker: Option<String>,
    pub window_model: Option<String>,
}

#[derive(Default)]
pub(crate) struct Settings {
    pub gateways: BTreeMap<String, Gateway>,
    pub legs: BTreeMap<String, Binding>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GatewayRow {
    base_url: Option<String>,
    credential_file: Option<String>,
}

/// Where the `default` gateway's missing fields come from.
#[derive(Default)]
pub(crate) struct Defaults {
    pub endpoint: Option<String>,
    /// Whether this host has a key file of its own.
    pub host_key: bool,
}

/// The `reliability.json` of this host; `Null` when it cannot be read.
pub(crate) fn host_config() -> Value {
    std::fs::read(crate::prompt::config_root().join("reliability.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null)
}

/// The binding of `config` with this host's home, endpoint and key file as defaults.
pub(crate) fn host_settings(config: &Value) -> Settings {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let defaults = Defaults {
        endpoint: crate::gateway_witness::configured_endpoint(),
        host_key: crate::gateway_witness::host_key_cause().is_none(),
    };
    settings(config, home.as_deref(), defaults)
}

/// Read the binding out of a parsed `reliability.json`. `home` expands a leading `~`.
pub(crate) fn settings(config: &Value, home: Option<&Path>, defaults: Defaults) -> Settings {
    let mut out = Settings::default();
    let provider = &config["health_provider"];
    if provider["version"] != 1 {
        return out;
    }
    for (id, row) in provider["gateways"].as_object().into_iter().flatten() {
        let canonical = !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
        let Ok(row) = GatewayRow::deserialize(row) else {
            continue;
        };
        if !canonical {
            continue;
        }
        let fallback = id == DEFAULT;
        let endpoint = row
            .base_url
            .or_else(|| defaults.endpoint.clone().filter(|_| fallback));
        let credential = match row.credential_file {
            Some(file) => expand(&file, home)
                .filter(|path| path.is_absolute())
                .map(Some),
            None => (fallback && defaults.host_key).then_some(None),
        };
        if let (Some(url), Some(credential)) =
            (endpoint.as_deref().and_then(health_url), credential)
        {
            out.gateways.insert(id.clone(), Gateway { url, credential });
        }
    }
    for (leg, row) in provider["legs"].as_object().into_iter().flatten() {
        if let Ok(binding) = Binding::deserialize(row) {
            if out.gateways.contains_key(&binding.gateway) {
                out.legs.insert(leg.clone(), binding);
            }
        }
    }
    out
}

fn expand(file: &str, home: Option<&Path>) -> Option<PathBuf> {
    let path = Path::new(file);
    match path.strip_prefix("~") {
        Ok(rest) => Some(home?.join(rest)),
        Err(_) => Some(path.to_path_buf()),
    }
}

/// HTTPS anywhere, plain HTTP on the loopback interface only; a terminal `/v1` is dropped.
pub(crate) fn health_url(base: &str) -> Option<String> {
    let mut url = Url::parse(base.trim()).ok()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let loopback = match url.host()? {
        Host::Ipv4(address) => address.is_loopback(),
        Host::Ipv6(address) => address.is_loopback(),
        Host::Domain(name) => name.eq_ignore_ascii_case("localhost"),
    };
    match url.scheme() {
        "https" => {}
        "http" if loopback => {}
        _ => return None,
    }
    let path = url.path().trim_end_matches('/');
    let path = path.strip_suffix("/v1").unwrap_or(path);
    let path = format!("{path}/api/monitoring/health");
    url.set_path(&path);
    Some(url.into())
}
