//! The health document of a configured gateway. The management key is read and sent here; no
//! value or error that leaves this module holds it.

use super::http;
use crate::provider_state_config::{self, Gateway};
use std::{collections::BTreeMap, time::Duration};

#[cfg(unix)]
const MAX_BODY: u64 = 1 << 20;

pub(crate) const NOT_CONFIGURED: &str = "gateway_not_configured";
pub(crate) const NO_CREDENTIAL: &str = "gateway_credential_unavailable";
pub(crate) const NO_ANSWER: &str = "gateway_unreachable";

/// What the gateway answered. It carries nothing of the request.
#[derive(Debug)]
pub(crate) struct Answer {
    pub status: u16,
    pub date: Option<String>,
    /// Wall-clock second of the receipt: the anchor of every relative time.
    pub received: i64,
    pub body: String,
}

/// Why this host has no key file of its own to bind a gateway to, if it has none.
pub(crate) fn host_key_cause() -> Option<&'static str> {
    http::default_credential_path()
        .is_none()
        .then_some(NO_CREDENTIAL)
}

/// One authenticated GET of `address`, which must be the health resource of a gateway this host
/// configures. A failure is one of the named causes.
pub(crate) fn health_get(address: &str, timeout: Duration) -> Result<Answer, &'static str> {
    let config = provider_state_config::host_config();
    let gateways = provider_state_config::host_settings(&config).gateways;
    get(address, timeout, &gateways)
}

fn get(
    address: &str,
    timeout: Duration,
    gateways: &BTreeMap<String, Gateway>,
) -> Result<Answer, &'static str> {
    // Only an address the operator bound to a key file gets a key, and no file is opened before.
    let gateway = gateways
        .values()
        .find(|gateway| gateway.url == address)
        .ok_or(NOT_CONFIGURED)?;
    let path = gateway
        .credential
        .clone()
        .or_else(http::default_credential_path)
        .ok_or(NO_CREDENTIAL)?;
    let key = key(&path).ok_or(NO_CREDENTIAL)?;
    send(address, &key, timeout).ok_or(NO_ANSWER)
}

/// The key of an owner-only credential file.
#[cfg(unix)]
fn key(path: &std::path::Path) -> Option<String> {
    use std::io::Read;
    let mut key = String::new();
    http::private_file(path)?.read_to_string(&mut key).ok()?;
    let key = key.trim();
    (!key.is_empty()).then(|| key.to_owned())
}

/// Without Unix mode bits no file can be shown to be private.
#[cfg(not(unix))]
fn key(_: &std::path::Path) -> Option<String> {
    None
}

/// No proxy, no redirect, a bounded body.
#[cfg(unix)]
fn send(address: &str, key: &str, timeout: Duration) -> Option<Answer> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .into();
    let mut response = agent
        .get(address)
        .header("Authorization", format!("Bearer {key}"))
        .call()
        .ok()?;
    let received = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    let date = response
        .headers()
        .get("date")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_to_string()
        .ok()?;
    Some(Answer {
        status,
        date,
        received,
        body,
    })
}

/// No key can be read here, so nothing is ever sent.
#[cfg(not(unix))]
fn send(_: &str, _: &str, _: Duration) -> Option<Answer> {
    None
}

#[cfg(test)]
#[path = "gateway_witness_health_tests.rs"]
mod tests;
