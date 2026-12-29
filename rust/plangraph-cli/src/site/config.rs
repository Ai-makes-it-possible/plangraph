//! The one site configuration file (docs/site-config.md): every host-specific value a
//! product command needs and the repository must not hold (host names, user paths,
//! keeper URL, token file paths). Data only; read from `$PLANGRAPH_SITE_CONFIG`, else
//! `~/.config/plangraph/site.toml`. A missing file yields the defaults below; a command
//! that needs an unset value names the key it looked for. Values are never printed.
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const ENV_VAR: &str = "PLANGRAPH_SITE_CONFIG";
pub const DEFAULT_PATH: &str = ".config/plangraph/site.toml";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SiteConfig {
    pub paths: Paths,
    pub work_places: Option<WorkPlaces>,
    pub host_run: HostRun,
    pub keeper: Keeper,
    pub resume: Resume,
    pub site_check: SiteCheck,
    pub lane_cleanup: LaneCleanup,
    pub land_app: LandApp,
    pub ci_waiting: CiWaiting,
    pub lab: pg_worker_core::lab_profile::Lab,
    /// Validate the site setting that the writer profile consumes.
    #[serde(rename = "sandbox")]
    _sandbox: pg_worker_core::host_readiness::codex_sandbox::SandboxSettings,
    /// Keeper project name -> its repository and pause, for `sessions.waiting`.
    pub projects: BTreeMap<String, Project>,
    pub sessions_waiting: SessionsWaiting,
}

/// Local writer directories and the mount paths excluded from growing work data.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WorkPlaces {
    pub hand_writer_root: Option<String>,
    pub build_root: Option<String>,
    pub must_not_grow: Vec<String>,
}

/// `[projects.NAME]`: one Keeper project.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Project {
    /// `owner/name` of its `origin`, or only the name.
    pub repository: Option<String>,
    /// A paused project is not reported as standing still.
    pub paused: bool,
}

/// `[sessions_waiting]`: the state files whose questions are watched.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SessionsWaiting {
    /// Paths or `*` patterns; `~/` expands to the home directory.
    pub state_files: Vec<String>,
}

/// `plangraph runner waiting`: whose repositories are read for CI jobs no runner takes.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CiWaiting {
    pub owners: Vec<String>,
}

/// Local paths; `~/` expands to the home directory.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Paths {
    /// The product checkout on this host (the keeper client runs its `src`).
    pub checkout: String,
    /// The host registry read by `pg_worker_core::hosts`.
    pub hosts: String,
    pub keeper_snapshot: String,
    /// The fleet bus client, when it is not `tools/fleet-msg` of the plangraph checkout.
    pub fleet_msg: Option<String>,
}

impl Default for Paths {
    fn default() -> Self {
        Self {
            checkout: "~/code/plangraph".into(),
            hosts: "~/.config/plangraph/hosts.json".into(),
            keeper_snapshot: "~/.local/share/plangraph/plan.snapshot.json".into(),
            fleet_msg: None,
        }
    }
}

/// `plangraph host-run`: the remote side. `$HOME` in a value expands on the remote host.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HostRun {
    /// Registry id or alias used when `--host` is absent.
    pub host: Option<String>,
    /// Registry repo id whose `root` is the remote main checkout.
    pub repo: String,
    /// Remote-tracking ref a pushed HEAD is compared with; also fetched remotely.
    pub base: String,
    pub jobs: u32,
    pub target_dir: String,
    pub work_dir: String,
    pub path_prepend: Vec<String>,
    pub tail_lines: u32,
}

impl Default for HostRun {
    fn default() -> Self {
        Self {
            host: None,
            repo: "plangraph".into(),
            base: "origin/main".into(),
            jobs: 16,
            target_dir: "$HOME/.cache/plangraph/cargo-target".into(),
            work_dir: "$HOME/.cache/plangraph".into(),
            path_prepend: vec!["$HOME/.cargo/bin".into()],
            tail_lines: 45,
        }
    }
}

/// `plangraph keeper --as ROLE`: one profile per keeper principal instead of a script each.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Keeper {
    pub url: Option<String>,
    pub python: String,
    pub timeout_s: u64,
    pub profiles: BTreeMap<String, KeeperProfile>,
    pub decision_source: crate::decision_ledger::Source,
    pub decision_rollback: Option<DecisionRollback>,
}

impl Default for Keeper {
    fn default() -> Self {
        Self {
            url: None,
            python: "python3".into(),
            timeout_s: 60,
            profiles: BTreeMap::new(),
            decision_source: crate::decision_ledger::Source::Log,
            decision_rollback: None,
        }
    }
}

/// Pair the drained Keeper sequence with the protected commit containing its export.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRollback {
    pub seq: u64,
    pub commit: String,
}

/// A principal names its token file only; the token itself never sits in this file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeeperProfile {
    pub token_file: String,
    pub url: Option<String>,
    pub timeout_s: Option<u64>,
}

/// `plangraph resume-digest --role`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Resume {
    pub stale_minutes: i64,
    /// Role -> keeper project whose ready list the digest shows.
    pub projects: BTreeMap<String, String>,
    /// Session name -> role, for names that do not follow `<role>-NNNN`.
    pub role_aliases: BTreeMap<String, String>,
}

impl Default for Resume {
    fn default() -> Self {
        Self {
            stale_minutes: 30,
            projects: BTreeMap::new(),
            role_aliases: BTreeMap::new(),
        }
    }
}

/// `plangraph lane-cleanup`: what this site keeps and how much one run may delete.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LaneCleanup {
    /// Branch names never deleted, besides the built-in ones; `name/**` covers a subtree.
    pub protected_branches: Vec<String>,
    pub max_deletes: usize,
}

impl Default for LaneCleanup {
    fn default() -> Self {
        Self {
            protected_branches: Vec::new(),
            max_deletes: 50,
        }
    }
}

impl LaneCleanup {
    pub fn protects(&self, branch: &str) -> bool {
        self.protected_branches.iter().any(|entry| {
            entry.strip_suffix("/**").map_or(entry == branch, |prefix| {
                branch
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with('/'))
            })
        })
    }
}

/// The land App that signs for branch deletes.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LandApp {
    pub key_file: String,
    /// The App id or client id that issues the token.
    pub issuer: Option<String>,
    /// Looked up through the API when unset.
    pub installation_id: Option<u64>,
    /// Derived from the delete remote; when set it has to be that same address.
    pub api_url: Option<String>,
}

impl Default for LandApp {
    fn default() -> Self {
        Self {
            key_file: "~/.config/plangraph/land-app.pem".into(),
            issuer: None,
            installation_id: None,
            api_url: None,
        }
    }
}

/// `plangraph doctor site`: where executables may not appear unless installed from the repo.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SiteCheck {
    pub dirs: Vec<ScanDir>,
    /// File names of third-party tools (not plangraph code) that may sit in a scanned dir.
    pub allow: Vec<String>,
}

impl Default for SiteCheck {
    fn default() -> Self {
        let dir = |path: &str, depth| ScanDir {
            path: path.into(),
            depth,
        };
        Self {
            dirs: vec![
                dir("~/.local/bin", 1),
                dir("~/.local/libexec", 1),
                dir("~/.local/share/plangraph/handoffs", 3),
            ],
            allow: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanDir {
    pub path: String,
    #[serde(default = "one")]
    pub depth: usize,
}

fn one() -> usize {
    1
}

impl SiteConfig {
    pub fn parse(text: &str) -> Result<Self, String> {
        // toml's message quotes the offending line, which may hold a value: keep only the key path.
        let config: Self = toml::from_str(text).map_err(|e: toml::de::Error| {
            let msg = e.message().to_owned();
            format!("site config invalid: {}", msg.lines().next().unwrap_or(""))
        })?;
        config.lab.validate()?;
        Ok(config)
    }

    /// The configured file, or the defaults when it does not exist.
    pub fn load(home: &Path) -> Result<Self, String> {
        Self::load_from(&path(home))
    }

    pub fn load_from(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(_) => Err("site config unreadable".into()),
        }
    }
}

pub fn path(home: &Path) -> PathBuf {
    std::env::var_os(ENV_VAR)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(DEFAULT_PATH))
}

/// `~` and `~/x` relative to `home`; anything else unchanged.
pub fn expand(home: &Path, value: &str) -> PathBuf {
    match value.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with('/') => home.join(&rest[1..]),
        _ => PathBuf::from(value),
    }
}

/// Resolve the landing hosts registry path from `PG_LANDING_HOSTS` or the site config.
pub fn resolve_hosts_path(env_get: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if let Some(p) = env_get("PG_LANDING_HOSTS").filter(|v| !v.trim().is_empty()) {
        return Some(PathBuf::from(p));
    }
    let home = crate::env::home_from(env_get)
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)?;
    let cfg_path = env_get(ENV_VAR)
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(DEFAULT_PATH));
    let cfg = SiteConfig::load_from(&cfg_path).ok()?;
    Some(expand(&home, &cfg.paths.hosts))
}
