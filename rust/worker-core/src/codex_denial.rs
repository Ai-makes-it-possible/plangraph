//! Opt-in filesystem denial for Plangraph and Codex credential paths.
use serde::{de::Error as _, Deserialize, Deserializer};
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
#[derive(Default)]
pub struct ReadBans(BTreeSet<PathBuf>);

impl ReadBans {
    /// Build a rule set from stand-in paths for launch fixtures.
    #[cfg(any(test, feature = "test-support"))]
    pub fn fixture(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut bans = Self::default();
        for path in paths {
            bans.add(path);
        }
        bans
    }

    /// Reject a launch whose effective Codex home differs from the prepared inventory.
    pub fn check_codex_home(&self, home: &Path) -> io::Result<()> {
        let mut effective = Self::default();
        effective.add(home.join("auth.json"));
        effective
            .0
            .is_subset(&self.0)
            .then_some(())
            .ok_or_else(|| io::Error::other("writer profile lacks the effective Codex home denial"))
    }

    /// Resolve the selected policy and the launch's paths without reading credential contents.
    pub fn current(cwd: &Path, lab_home: Option<&Path>) -> io::Result<Option<Self>> {
        match env::var_os(ENABLE) {
            None => return Ok(None),
            Some(value) if value.is_empty() || value == "0" => return Ok(None),
            Some(value) if value == "1" => {}
            Some(_) => return Err(io::Error::other("native writer read denial expects 0 or 1")),
        }
        Self::load(&std::path::absolute(cwd)?, lab_home, |key| {
            env::var_os(key)
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
        })
        .map(Some)
    }

    /// Read the public site inventory and resolve paths relative to their consumers.
    fn load(
        cwd: &Path,
        lab_home: Option<&Path>,
        path: impl Fn(&str) -> Option<PathBuf>,
    ) -> io::Result<Self> {
        let home = path("HOME")
            .or_else(|| path("USERPROFILE"))
            .filter(|p| p.is_absolute())
            .ok_or_else(|| {
                io::Error::other("credential denial requires an absolute account home")
            })?;
        let config = home.join(".config/plangraph");
        let site = path("PLANGRAPH_SITE_CONFIG").unwrap_or_else(|| config.join("site.toml"));
        let site = match fs::read_to_string(site) {
            Ok(text) => toml::from_str::<Site>(&text)
                .map_err(|_| io::Error::other("invalid credential denial site settings"))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Site::default(),
            Err(error) => return Err(error),
        };
        let mut result = Self::default();
        let xdg = path("XDG_CONFIG_HOME")
            .filter(|p| p.is_absolute())
            .map(|p| p.join("plangraph"))
            .unwrap_or_else(|| config.clone());
        for dir in [config, xdg, home.join(".local/share/plangraph")] {
            for name in ["keeper.json", "reader.json"] {
                result.add(dir.join(name));
            }
        }
        result.add(home.join(".codex/auth.json"));
        if let Some(dir) = path("CODEX_HOME") {
            result.add(cwd.join(dir).join("auth.json"));
        }
        if let Some(dir) = lab_home {
            result.add(std::path::absolute(dir)?.join("auth.json"));
        }
        let selected = ["PG_CONFIG", "PG_TOKEN_FILE"].into_iter().filter_map(&path);
        let principals = site.keeper.profiles.into_values().map(|p| p.token_file);
        for path in selected
            .chain(principals)
            .chain(site.sandbox.additional_read_bans)
        {
            if path.as_os_str().is_empty() {
                continue;
            }
            if let Ok(suffix) = path.strip_prefix("~/") {
                result.add(home.join(suffix));
            } else {
                result.add(std::path::absolute(&path)?);
                result.add(cwd.join(path));
            }
        }
        Ok(result)
    }

    /// Record the original path and its effective location, even for an absent leaf.
    fn add(&mut self, path: PathBuf) {
        // An auth file may not exist yet beneath a symlinked Codex home.
        for parent in path.ancestors() {
            if let Ok(canonical) = parent.canonicalize() {
                let tail = path.strip_prefix(parent).expect("credential path ancestor");
                self.0.insert(if tail.as_os_str().is_empty() {
                    canonical
                } else {
                    canonical.join(tail)
                });
                break;
            }
        }
        self.0.insert(path);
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
    fn checked_rules(&self, rules: &[String]) -> io::Result<()> {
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
        self.0
            .iter()
            .all(|path| rule(path) == Some("none"))
            .then_some(())
            .ok_or_else(invalid)
    }
}

fn quote(path: &Path) -> io::Result<String> {
    let quoted =
        serde_json::to_string(path).map_err(|_| io::Error::other("sandbox path is not UTF-8"))?;
    Ok(quoted.replace('\u{7f}', "\\u007f"))
}
