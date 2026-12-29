//! Opt-in filesystem denial for Plangraph and Codex credential paths.
use serde::{de::Error as _, Deserialize, Deserializer, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    path::{Path, PathBuf},
};

#[path = "codex_denial_probe.rs"]
mod probe;
pub use probe::{read_denial_child, ReadDenialProbe, READ_DENIAL_CHILD};

const ENABLE: &str = "PLANGRAPH_NATIVE_WRITER_READ_DENIAL";
const PROFILE: &str = "default_permissions=\"writer\"";
const NETWORK: &str = "permissions.writer.network.enabled=true";
const FILESYSTEM: &str = "permissions.writer.filesystem=";
const SITE_UNAVAILABLE: &str = "credential denial site settings unavailable";
const HOME_UNAVAILABLE: &str = "credential denial requires an absolute account home";

/// Additional credential paths in public site configuration.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SandboxSettings {
    #[serde(deserialize_with = "absolute_or_home_paths")]
    additional_read_bans: Vec<PathBuf>,
}

fn absolute_or_home_paths<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<PathBuf>, D::Error> {
    let paths = Vec::<PathBuf>::deserialize(de)?;
    paths
        .iter()
        .all(|path| path.is_absolute() || path.starts_with("~/"))
        .then_some(paths)
        .ok_or_else(|| D::Error::custom("additional_read_bans requires absolute or ~/ paths"))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Site {
    sandbox: SandboxSettings,
    keeper: Keeper,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Keeper {
    profiles: BTreeMap<String, Principal>,
}

#[derive(Deserialize)]
struct Principal {
    token_file: PathBuf,
}
/// Required denials for one launch, including known aliases of credential paths.
#[derive(Default, Deserialize, Serialize)]
pub struct ReadBans(BTreeSet<PathBuf>);

impl ReadBans {
    /// Build a rule set from stand-in paths for launch fixtures.
    #[cfg(any(test, feature = "test-support"))]
    pub fn fixture(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        Self::resolve(paths).unwrap()
    }
    /// Reject a launch whose effective Codex home differs from the prepared inventory.
    pub fn check_codex_home(&self, home: &Path) -> io::Result<()> {
        self.covers(Self::resolve([home.join("auth.json")])?)
    }
    /// Re-resolve bound paths, including selectors no longer present in this CLI's environment.
    pub fn revalidate(&self, mut active: Self) -> io::Result<()> {
        active.0.extend(Self::resolve(self.0.iter().cloned())?.0);
        self.covers(active)
    }
    fn covers(&self, active: Self) -> io::Result<()> {
        active
            .0
            .is_subset(&self.0)
            .then_some(())
            .ok_or_else(|| io::Error::other("credential denial paths changed"))
    }
    /// Resolve the selected policy and the launch's paths without reading credential contents.
    pub fn current(cwd: &Path, lab: Option<&Path>, admitted: bool) -> io::Result<Option<Self>> {
        match (admitted, env::var(ENABLE).as_deref()) {
            (true, _) | (false, Ok("1")) => {}
            (false, Ok("" | "0") | Err(env::VarError::NotPresent)) => return Ok(None),
            _ => return Err(io::Error::other("native writer read denial expects 0 or 1")),
        }
        let cwd = std::path::absolute(cwd)?;
        let path = |key: &str| {
            env::var_os(key)
                .filter(|p| !p.is_empty())
                .map(Into::<PathBuf>::into)
        };
        let home = path("HOME")
            .or_else(|| path("USERPROFILE"))
            .filter(|p| p.is_absolute())
            .ok_or_else(|| io::Error::other(HOME_UNAVAILABLE))?;
        let config = home.join(".config/plangraph");
        let selected = path("PLANGRAPH_SITE_CONFIG");
        let default = config.join("site.toml");
        let text = match fs::read_to_string(selected.as_ref().unwrap_or(&default)) {
            Err(e) if selected.is_none() && e.kind() == io::ErrorKind::NotFound => String::new(),
            read => read.map_err(|_| io::Error::other(SITE_UNAVAILABLE))?,
        };
        let site: Site = toml::from_str(&text)
            .map_err(|_| io::Error::other("invalid credential denial site settings"))?;
        let xdg = path("XDG_CONFIG_HOME").filter(|p| p.is_absolute());
        let xdg = xdg.map_or_else(|| config.clone(), |p| p.join("plangraph"));
        let defaults = [config, xdg, home.join(".local/share/plangraph")]
            .into_iter()
            .flat_map(|dir| [dir.join("keeper.json"), dir.join("reader.json")]);
        let codex_home = path("CODEX_HOME").map(|dir| cwd.join(dir));
        let lab_home = lab.map(std::path::absolute).transpose()?;
        let codex = [Some(home.join(".codex")), codex_home, lab_home]
            .into_iter()
            .flatten()
            .map(|dir| dir.join("auth.json"));
        let selected = ["PG_CONFIG", "PG_TOKEN_FILE"].into_iter().filter_map(&path);
        let principals = site.keeper.profiles.into_values().map(|p| p.token_file);
        let mut paths: Vec<_> = defaults.chain(codex).collect();
        for path in selected
            .chain(principals)
            .chain(site.sandbox.additional_read_bans)
        {
            if let Ok(suffix) = path.strip_prefix("~/") {
                paths.push(home.join(suffix));
            } else if !path.as_os_str().is_empty() {
                paths.extend([std::path::absolute(&path)?, cwd.join(path)]);
            }
        }
        Self::resolve(paths).map(Some)
    }
    /// Select the reserved probe beneath an existing configured directory denial.
    pub(crate) fn configured_marker(&self) -> io::Result<PathBuf> {
        self.0
            .iter()
            .find(|path| {
                path.ends_with("plangraph-denial-probe")
                    && path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
            })
            .map(|path| path.join("marker"))
            .ok_or_else(|| io::Error::other("no configured plangraph-denial-probe directory"))
    }
    /// Record the original path and its effective location, even for an absent leaf.
    fn resolve(paths: impl IntoIterator<Item = PathBuf>) -> io::Result<Self> {
        let unresolved = || io::Error::other("unresolved credential denial path");
        let mut result = BTreeSet::new();
        for path in paths {
            let missing = |p: &&Path| {
                p.symlink_metadata()
                    .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            };
            let parent = path
                .ancestors()
                .find(|p| !missing(p))
                .ok_or_else(unresolved)?;
            let mut canonical = parent.canonicalize().map_err(|_| unresolved())?;
            canonical.extend(path.strip_prefix(parent).expect("credential path ancestor"));
            result.extend([canonical, path]);
        }
        Ok(Self(result))
    }
    /// Build the named Codex profile with the writer's existing writable roots.
    pub fn args(&self, roots: &[PathBuf]) -> io::Result<Vec<String>> {
        let mut entries = vec![r#"":root"="read",":tmpdir"="write",":slash_tmp"="write",":project_roots"={"."="write"}"#.to_owned()];
        for path in roots.iter().collect::<BTreeSet<_>>() {
            if !self.0.contains(path) {
                entries.push(format!("{}=\"write\"", quote(path)?));
            }
        }
        for path in &self.0 {
            entries.push(format!("{}=\"none\"", quote(path)?));
        }
        let table = format!("{FILESYSTEM}{{{}}}", entries.join(","));
        Ok(["-c", PROFILE, "-c", NETWORK, "-c", &table]
            .map(str::to_owned)
            .into())
    }
    /// Verify required rules in the resolved launch before mirroring its private read.
    fn checked_rules<'a>(&self, rules: &'a [String]) -> io::Result<&'a str> {
        let invalid = || io::Error::other("writer profile lacks a required credential denial");
        let ["-c", PROFILE, "-c", NETWORK, "-c", filesystem] =
            rules.iter().map(String::as_str).collect::<Vec<_>>()[..]
        else {
            return Err(invalid());
        };
        let table = filesystem.strip_prefix(FILESYSTEM).ok_or_else(invalid)?;
        let parsed: BTreeMap<String, toml::Table> =
            toml::from_str(&format!("rules={table}")).map_err(|_| invalid())?;
        let paths = parsed.get("rules").ok_or_else(invalid)?;
        let rule = |path: &PathBuf| paths.get(path.to_str()?)?.as_str();
        filesystem
            .trim_end()
            .strip_suffix('}')
            .filter(|_| self.0.iter().all(|path| rule(path) == Some("none")))
            .ok_or_else(invalid)
    }
}

fn quote(path: &Path) -> io::Result<String> {
    let quoted =
        serde_json::to_string(path).map_err(|_| io::Error::other("sandbox path is not UTF-8"))?;
    Ok(quoted.replace('\u{7f}', "\\u007f"))
}
