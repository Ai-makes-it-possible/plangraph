//! Read transport settings without evaluating shell code or exporting credentials.
use og_memory::http::Http;
use pg_worker_core::remote_steps::parse_env_file;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

/// Honor process settings first, then the per-user transport config.
pub(crate) fn configured_transport() -> Result<Http, &'static str> {
    if let (Ok(base), Some(token)) = (
        std::env::var("OG_MEMORY_BASE_URL"),
        std::env::var_os("OG_MEMORY_TOKEN_FILE"),
    ) {
        return connect(&base, Path::new(&token));
    }
    let config = match std::fs::read_to_string(config_path()?) {
        Ok(config) => parse_env_file(&config)
            .map_err(|_| "HttpConfigurationUnavailable")?
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("HttpUnconfigured"),
        Err(_) => return Err("HttpConfigurationUnavailable"),
    };
    let base = std::env::var("OG_MEMORY_BASE_URL")
        .ok()
        .or_else(|| config.get("OG_MEMORY_BASE_URL").cloned())
        .ok_or("HttpUnconfigured")?;
    let token = std::env::var_os("OG_MEMORY_TOKEN_FILE")
        .or_else(|| config.get("OG_MEMORY_TOKEN_FILE").map(Into::into))
        .ok_or("HttpUnconfigured")?;
    connect(&base, Path::new(&token))
}

/// Use the same per-user config directory as the launcher.
fn config_path() -> Result<PathBuf, &'static str> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|s| !s.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })
        .map(|dir| dir.join("plangraph/og-memory.env"))
        .ok_or("HttpUnconfigured")
}

/// Validate transport settings with payload-free failures.
fn connect(base: &str, token: &Path) -> Result<Http, &'static str> {
    if base.is_empty() || token.as_os_str().is_empty() {
        return Err("HttpUnconfigured");
    }
    Http::new(base, token, Duration::from_secs(10)).map_err(|_| "HttpConfigurationUnavailable")
}
