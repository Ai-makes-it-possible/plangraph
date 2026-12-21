//! Read transport settings without evaluating shell code or exporting credentials.
use crate::http::Http;
use pg_worker_core::remote_steps::parse_env_file;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

const WRITER_TERMS_KEY: &str = "OG_MEMORY_WRITER_PRIVATE_TERMS_FILE";
const READER_FILE: &str = "og-memory.env";
const READER_BASE: &str = "OG_MEMORY_BASE_URL";
const READER_TOKEN: &str = "OG_MEMORY_TOKEN_FILE";

/// Honor process settings first, then the per-user transport config.
pub fn configured_transport(writer: bool, timeout: Duration) -> Result<Http, &'static str> {
    let (file, base_key, token_key, missing) = if writer {
        (
            "og-memory-writer.env",
            "OG_MEMORY_WRITER_BASE_URL",
            "OG_MEMORY_WRITER_TOKEN_FILE",
            "WriterHttpUnconfigured",
        )
    } else {
        (READER_FILE, READER_BASE, READER_TOKEN, "HttpUnconfigured")
    };
    let base = std::env::var(base_key).ok();
    let token = std::env::var_os(token_key);
    let terms = std::env::var_os(WRITER_TERMS_KEY);
    let config = if let Some(path) =
        (base.is_none() || token.is_none() || (writer && terms.is_none()))
            .then(|| config_path(file))
            .flatten()
    {
        read_env(&path)?
    } else {
        Default::default()
    };
    let base = base
        .or_else(|| config.get(base_key).cloned())
        .ok_or(missing)?;
    let token = token
        .or_else(|| config.get(token_key).map(Into::into))
        .ok_or(missing)?;
    if base.is_empty() || token.is_empty() {
        return Err(missing);
    }
    if writer {
        if !Http::is_writer_graph(&base) {
            return Err("InvalidWriterGraph");
        }
        let path = terms
            .or_else(|| config.get(WRITER_TERMS_KEY).map(Into::into))
            .ok_or("WriterPrivacyUnconfigured")?;
        return Http::new_writer(&base, Path::new(&token), Path::new(&path), timeout)
            .map_err(|_| "HttpConfigurationUnavailable");
    }
    Http::new(&base, Path::new(&token), timeout).map_err(|_| "HttpConfigurationUnavailable")
}

/// Validate systemd's reader settings with the runtime credential rules.
pub fn missing_snapshot_inputs(config_dir: &Path) -> Vec<&'static str> {
    let Ok(config) = read_env(&config_dir.join(READER_FILE)) else {
        return vec!["valid og-memory.env"];
    };
    let mut missing = Vec::new();
    if config
        .get(READER_BASE)
        .is_none_or(|base| !Http::snapshot_base(base))
    {
        missing.push("OG_MEMORY_BASE_URL for the plangraph graph");
    }
    if config.get(READER_TOKEN).is_none_or(|value| {
        let path = Path::new(value);
        !path.is_absolute() || crate::credentials::read_token(path).is_err()
    }) {
        missing.push(READER_TOKEN);
    }
    missing
}

/// Read the file layer used by the reader and writer transports.
fn read_env(path: &Path) -> Result<BTreeMap<String, String>, &'static str> {
    match std::fs::read_to_string(path) {
        Ok(config) => Ok(parse_env_file(config.trim_start_matches('\u{feff}'))
            .map_err(|_| "HttpConfigurationUnavailable")?
            .into_iter()
            .collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(_) => Err("HttpConfigurationUnavailable"),
    }
}

/// Use the same per-user config directory as the launcher.
fn config_path(file: &str) -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|s| !s.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })
        .map(|dir| dir.join("plangraph").join(file))
}
