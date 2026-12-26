use super::super::{config, queue::repository_slug};
use serde::Deserialize;
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    pub repository: String,
    pub label: String,
    pub runner_image: String,
    pub proxy_image: String,
    pub memory: String,
    pub processes: u32,
    pub cpus: f64,
    pub allowed_hosts: Vec<String>,
}

impl Config {
    /// Validate every value before it is used in a Docker or GitHub command.
    pub(super) fn load(path: &Path) -> Result<Self, String> {
        let cfg: Self = config::load_toml(path, config::parse_toml)?;
        if !repository_slug(&cfg.repository) {
            return Err("config: repository must be OWNER/REPO".into());
        }
        if cfg.label.len() > 100
            || !safe_argument(&cfg.label, b"-_.")
            || cfg.label.eq_ignore_ascii_case("self-hosted")
        {
            return Err("config: label must be one dedicated custom runner label".into());
        }
        if cfg.runner_image == cfg.proxy_image
            || !safe_argument(&cfg.runner_image, b"-_.:/")
            || !safe_argument(&cfg.proxy_image, b"-_.:/")
        {
            return Err("config: runner_image and proxy_image must be distinct image tags".into());
        }
        if !valid_memory(&cfg.memory)
            || cfg.processes == 0
            || !cfg.cpus.is_finite()
            || cfg.cpus <= 0.0
        {
            return Err("config: set positive memory, processes and cpus limits".into());
        }
        if cfg.allowed_hosts.is_empty() || !cfg.allowed_hosts.iter().all(|host| valid_domain(host))
        {
            return Err(
                "config: allowed_hosts requires DNS names or dot-prefixed DNS suffixes".into(),
            );
        }
        Ok(cfg)
    }
}

/// Keep labels and image tags literal, and refuse leading option syntax.
fn safe_argument(value: &str, extra: &[u8]) -> bool {
    value
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
}

/// Accept a byte count or a Docker binary unit without signs or whitespace.
fn valid_memory(value: &str) -> bool {
    let digits = value.strip_suffix(['b', 'k', 'm', 'g']).unwrap_or(value);
    digits.bytes().all(|b| b.is_ascii_digit()) && digits.parse::<u64>().is_ok_and(|n| n > 0)
}

/// Keep IP literals and Squid directive syntax out of the hostname ACL.
fn valid_domain(value: &str) -> bool {
    let domain = value.strip_prefix('.').unwrap_or(value);
    let Some((_, top)) = domain.rsplit_once('.') else {
        return false;
    };
    domain.len() <= 253
        && top.bytes().all(|b| b.is_ascii_alphabetic())
        && domain
            .split('.')
            .all(|part| part.len() <= 63 && !part.ends_with('-') && safe_argument(part, b"-"))
}
