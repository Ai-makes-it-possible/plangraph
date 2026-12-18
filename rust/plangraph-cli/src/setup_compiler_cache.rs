use pg_worker_core::compiler_cache;
use std::path::Path;
use toml::{map::Map, Value};

/// Merge the host cache defaults and migrate obsolete settings out of Cargo's global environment.
pub(super) fn config(home: &Path, old: Option<&[u8]>) -> Result<Vec<u8>, String> {
    if compiler_cache::directory(home).is_none() {
        return Err("host profile has no SCCACHE_DIR".into());
    }
    let wrapper = home.join(".local/bin/sccache");
    let wrapper = wrapper.to_str().ok_or("sccache path is not UTF-8")?;
    let mut config = match old {
        Some(bytes) => toml::from_str::<Map<String, Value>>(
            std::str::from_utf8(bytes).map_err(|_| "Cargo configuration is not UTF-8")?,
        )
        .map_err(|_| "invalid Cargo configuration")?,
        None => Map::new(),
    };
    let original = config.clone();
    let empty_table = || Value::Table(Map::new());
    let build = config
        .entry("build")
        .or_insert_with(empty_table)
        .as_table_mut()
        .ok_or("invalid Cargo build table")?;
    if let Some(existing) = build.get("rustc-wrapper") {
        let existing = existing.as_str().ok_or("invalid Cargo rustc-wrapper")?;
        if !existing.is_empty()
            && Path::new(existing)
                .file_name()
                .is_none_or(|name| name != "sccache")
        {
            return Err("Cargo already configures another compiler wrapper".into());
        }
    }
    build.insert("rustc-wrapper".into(), Value::String(wrapper.into()));
    let env = config
        .entry("env")
        .or_insert_with(empty_table)
        .as_table_mut()
        .ok_or("invalid Cargo env table")?;
    for key in [
        "SCCACHE_DIR",
        "SCCACHE_CACHE_SIZE",
        "SCCACHE_IGNORE_SERVER_IO_ERROR",
        "SCCACHE_LOG",
    ] {
        env.remove(key);
    }
    if env.get("SCCACHE_ERROR_LOG").and_then(Value::as_str)
        == Some(compiler_cache::SERVICE_REQUIRED_LOG)
    {
        env.remove("SCCACHE_ERROR_LOG");
    }
    for (key, value) in compiler_cache::client_env() {
        env.insert(
            key.into(),
            Value::String(value.into_string().map_err(|_| "invalid sccache setting")?),
        );
    }
    if config == original {
        return Ok(old.unwrap_or_default().to_vec());
    }
    toml::to_string(&config)
        .map(String::into_bytes)
        .map_err(|_| "cannot serialize Cargo config".into())
}
