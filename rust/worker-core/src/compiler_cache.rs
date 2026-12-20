//! Client settings and statistics for the systemd-owned local compiler cache.
use serde::Deserialize;
#[cfg(target_os = "linux")]
use std::time::Duration;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

pub const DIRECTORY: &str = "SCCACHE_DIR";
/// Unopenable log used to refuse fallback daemon startup on managed builds.
#[cfg(target_os = "linux")]
pub const SERVICE_REQUIRED_LOG: &str = "/dev/null/plangraph-sccache-service-required";
#[cfg(target_os = "linux")]
const SERVER_SOCKET: &str = "SCCACHE_SERVER_UDS";
const HOST_ENV: &str = ".config/plangraph/plangraph.env";

/// The host service's configured cache directory. Older host profiles may omit it.
pub fn directory(home: &Path) -> Option<PathBuf> {
    let profile = std::fs::read_to_string(home.join(HOST_ENV)).ok()?;
    crate::remote_steps::parse_env_file(&profile)
        .ok()?
        .into_iter()
        .find(|(key, _)| key == DIRECTORY)
        .map(|(_, value)| PathBuf::from(value))
        .filter(|path| path.is_absolute())
}

/// Locate the single service endpoint in the systemd user runtime directory.
#[cfg(target_os = "linux")]
fn endpoint() -> PathBuf {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        // SAFETY: geteuid reads the calling process identity and takes no pointers.
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::geteuid() })));
    runtime.join("plangraph-sccache/socket")
}

/// Client defaults safe to persist in Cargo configuration, including for callers with private sockets.
#[cfg(target_os = "linux")]
pub fn client_env() -> [(&'static str, std::ffi::OsString); 4] {
    [
        (SERVER_SOCKET, endpoint().into_os_string()),
        ("SCCACHE_CLIENT_SIDE", "1".into()),
        ("SCCACHE_ALLOW_INCREMENTAL", "1".into()),
        // A crate can embed these values through env! and observe the original paths.
        (
            "SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS",
            "CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH,OUT_DIR".into(),
        ),
    ]
}

/// Point managed Cargo commands at the host service and refuse daemon startup.
pub fn configure(command: &mut Command) {
    #[cfg(target_os = "linux")]
    if let Some(home) = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| directory(home).is_some())
    {
        command
            .env("RUSTC_WRAPPER", home.join(".local/bin/sccache"))
            .envs(client_env())
            // sccache requires an open log to start a daemon. Keep this guard on
            // managed commands so a private socket selected by raw Cargo can start.
            .env("SCCACHE_ERROR_LOG", SERVICE_REQUIRED_LOG)
            .env("SCCACHE_IGNORE_SERVER_IO_ERROR", "0")
            .env_remove("SCCACHE_LOG")
            .env_remove("SCCACHE_START_SERVER");
        configure_basedir(command);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

/// Discover a launch's compiler wrapper and discard stale cache settings.
pub(crate) fn configure_launch(
    env: &mut BTreeMap<String, String>,
    home: Option<&Path>,
    host: &dyn Fn(&str) -> Option<String>,
) {
    use std::ffi::OsStr;
    let get = |name: &str| {
        env.get(name)
            .filter(|value| !value.is_empty())
            .cloned()
            .or_else(|| host(name).filter(|value| !value.is_empty()))
    };
    let search = env.get("PATH").cloned().or_else(|| host("PATH"));
    let find = |name: &str| {
        crate::env_check::find_cli(
            name,
            Some(OsStr::new(search.as_deref().unwrap_or_default())),
        )
        .and_then(|path| std::path::absolute(path).ok())
    };
    let is_sccache = |name: &str| {
        Path::new(name)
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| {
                name.eq_ignore_ascii_case("sccache") || name.eq_ignore_ascii_case("sccache.exe")
            })
    };
    let inherited = get("RUSTC_WRAPPER");
    let existing = inherited.as_deref().and_then(find);
    let named = get("PLANGRAPH_SCCACHE");
    let sccache = if let Some(name) = named {
        find(&name)
    } else {
        existing
            .clone()
            .filter(|_| inherited.as_deref().is_some_and(is_sccache))
            .or_else(|| home.and_then(|home| find(home.join(".local/bin/sccache").to_str()?)))
            .or_else(|| find("sccache"))
    };
    let wrapper = existing
        .as_ref()
        .filter(|_| inherited.as_deref().is_some_and(|name| !is_sccache(name)))
        .or(sccache.as_ref());
    let cap = get("PLANGRAPH_SCCACHE_CACHE_SIZE")
        .or_else(|| get("SCCACHE_CACHE_SIZE"))
        .unwrap_or_else(|| "20G".into());
    let directory = get(DIRECTORY).or_else(|| {
        home.map(|home| {
            self::directory(home)
                .unwrap_or_else(|| home.join(".cache/plangraph/sccache"))
                .to_string_lossy()
                .into_owned()
        })
    });
    env.remove("RUSTC_WRAPPER");
    env.remove(DIRECTORY);
    if let Some(wrapper) = wrapper.and_then(|path| path.to_str()) {
        env.insert("RUSTC_WRAPPER".into(), wrapper.into());
    }
    if wrapper.is_some() && wrapper == sccache.as_ref() {
        env.insert("SCCACHE_CACHE_SIZE".into(), cap);
        if let Some(directory) = directory {
            env.insert(DIRECTORY.into(), directory);
        }
    }
}

/// Normalize paths from equivalent Git worktrees while preserving explicit cache bases.
#[cfg(target_os = "linux")]
fn configure_basedir(command: &mut Command) {
    const BASEDIRS: &str = "SCCACHE_BASEDIRS";
    if command.get_envs().any(|(key, _)| key == BASEDIRS) || std::env::var_os(BASEDIRS).is_some() {
        return;
    }
    let cwd = command
        .get_current_dir()
        .map_or_else(std::env::current_dir, std::path::absolute);
    if let Ok(cwd) = cwd {
        if let Some(checkout) = cwd.ancestors().find(|parent| parent.join(".git").exists()) {
            command.env(BASEDIRS, checkout);
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    pub hits: u64,
    pub misses: u64,
    pub cache_errors: u64,
    pub read_errors: u64,
    pub write_errors: u64,
    pub timeouts: u64,
}

#[derive(Deserialize)]
struct Count {
    counts: BTreeMap<String, u64>,
}

#[derive(Deserialize)]
struct RawStats {
    cache_hits: Count,
    cache_misses: Count,
    cache_errors: Count,
    cache_read_errors: u64,
    cache_write_errors: u64,
    cache_timeouts: u64,
}

#[derive(Deserialize)]
struct ServerInfo {
    stats: RawStats,
    effective_cache_mode: Option<String>,
}

impl Stats {
    /// Decode server statistics and reject the empty response sccache emits when disconnected.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let ServerInfo {
            stats,
            effective_cache_mode,
        } = serde_json::from_slice(bytes).map_err(|error| format!("sccache stats: {error}"))?;
        if effective_cache_mode.is_none() {
            return Err("plangraph-sccache.service is unreachable".into());
        }
        Ok(Self {
            hits: stats.cache_hits.counts.values().sum(),
            misses: stats.cache_misses.counts.values().sum(),
            cache_errors: stats.cache_errors.counts.values().sum(),
            read_errors: stats.cache_read_errors,
            write_errors: stats.cache_write_errors,
            timeouts: stats.cache_timeouts,
        })
    }

    /// Percent of completed lookups that hit. Without any lookups the rate is undefined.
    pub fn hit_rate(&self) -> Option<f64> {
        let lookups = self.hits + self.misses;
        (lookups != 0).then(|| self.hits as f64 * 100.0 / lookups as f64)
    }

    /// Read errors can already be present in cache_errors, so use the larger counter.
    pub fn errors(&self) -> u64 {
        self.cache_errors.max(self.read_errors) + self.write_errors + self.timeouts
    }
}

/// Read the configured daemon without starting it. The stats command is read-only.
#[cfg(target_os = "linux")]
pub fn stats(home: &Path) -> Result<Stats, String> {
    let mut command = Command::new(home.join(".local/bin/sccache"));
    command
        .args(["--show-stats", "--stats-format", "json"])
        .env(SERVER_SOCKET, endpoint())
        .env_remove("SCCACHE_START_SERVER");
    let bytes = crate::host_command::output(&mut command, Duration::from_secs(5))
        .map_err(|error| format!("plangraph-sccache.service stats: {error}"))?;
    Stats::parse(&bytes)
}
