//! Filesystem permissions shared by Codex writers and host readiness.
use serde::{de::Error as _, Deserialize, Deserializer};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    path::{Path, PathBuf},
};

#[rustfmt::skip]
const HOME_BANS: &[&str] = &[
    ".ssh", ".config/gh", ".git-credentials", ".netrc", ".codex/auth.json",
    ".claude/.credentials.json", ".claude.json", ".local/share/opencode/auth.json",
    ".gemini", ".aws", ".azure", ".config/gcloud", ".kube", ".docker/config.json",
    ".npmrc", ".pypirc", concat!(".cargo/", "credentials.toml"), ".gnupg", ".password-store",
    ".local/share/plangraph/keeper.json",
];
#[rustfmt::skip]
const PLANGRAPH_BANS: &[&str] = &[
    "keeper.json", "keeper.json.*", "*.token", "*.key", "*.pem", "claim-heartbeat", "plangraph.env",
    "og-memory.env", "gh-token.env", "land-queue.env", "render.env", "keeper-backup.env",
];
const PROFILE: &str = "default_permissions=\"writer\"";
const NETWORK: &str = "permissions.writer.network.enabled=true";
const FILESYSTEM: &str = "permissions.writer.filesystem=";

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

#[derive(Default)]
pub struct ReadBans(BTreeSet<PathBuf>);

pub fn expand_site_path(home: &Path, path: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with('/') => home.join(&rest[1..]),
        _ => PathBuf::from(path),
    }
}

fn expand_home(home: &Path, path: PathBuf) -> PathBuf {
    match path.strip_prefix("~/") {
        Ok(rest) => home.join(rest),
        Err(_) => path,
    }
}

impl ReadBans {
    /// Resolve the host inventory and optional lab home without opening the credential files.
    pub fn current(extra_home: Option<&Path>) -> io::Result<Self> {
        Self::from_env(extra_home, |name| {
            env::var_os(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
    }

    fn from_env(
        extra_home: Option<&Path>,
        path: impl Fn(&str) -> Option<PathBuf>,
    ) -> io::Result<Self> {
        let home = path("HOME")
            .or_else(|| path("USERPROFILE"))
            .filter(|home| home.is_absolute())
            .ok_or_else(|| io::Error::other("account home is unavailable"))?;
        let site = path("PLANGRAPH_SITE_CONFIG")
            .unwrap_or_else(|| home.join(".config/plangraph/site.toml"));
        let mut bans = Self::load(&home, &site)?;
        if let Some(config) = path("XDG_CONFIG_HOME").filter(|path| path.is_absolute()) {
            bans.add(&config.join("gh"));
            bans.add_plangraph(&config);
        }
        let names = ["PG_TOKEN_FILE", "OG_MEMORY_TOKEN_FILE", "SSH_AUTH_SOCK"];
        for token in names.into_iter().filter_map(&path) {
            bans.add(&std::path::absolute(expand_home(&home, token))?);
        }
        for codex_home in path("CODEX_HOME")
            .into_iter()
            .chain(extra_home.map(Path::to_owned))
        {
            bans.add(&std::path::absolute(codex_home)?.join("auth.json"));
        }
        Ok(bans)
    }

    pub fn load(home: &Path, site: &Path) -> io::Result<Self> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Site {
            sandbox: SandboxSettings,
            keeper: Keeper,
        }
        #[derive(Default, Deserialize)]
        struct Keeper {
            #[serde(default)]
            profiles: BTreeMap<String, Principal>,
        }
        #[derive(Deserialize)]
        struct Principal {
            token_file: String,
        }
        let settings = match fs::read_to_string(site) {
            Ok(text) => toml::from_str::<Site>(&text)
                .map_err(|_| io::Error::other("invalid sandbox site settings"))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Site::default(),
            Err(error) => return Err(error),
        };
        let mut bans = Self::default();
        HOME_BANS.iter().for_each(|path| bans.add(&home.join(path)));
        bans.add_plangraph(&home.join(".config"));
        for path in settings.sandbox.additional_read_bans {
            bans.add(&expand_home(home, path));
        }
        for Principal { token_file } in settings.keeper.profiles.into_values() {
            if !token_file.is_empty() {
                bans.add(&std::path::absolute(expand_site_path(home, &token_file))?);
            }
        }
        Ok(bans)
    }

    /// Keep public site settings accessible while denying private Plangraph files at this root.
    fn add_plangraph(&mut self, config: &Path) {
        let directory = config.join("plangraph");
        let canonical = directory.canonicalize().ok();
        for root in [Some(directory), canonical].into_iter().flatten() {
            for name in PLANGRAPH_BANS {
                self.add(&root.join(name));
            }
        }
    }

    fn add(&mut self, path: &Path) {
        self.0.insert(path.into());
        if let Ok(target) = path.canonicalize() {
            self.0.insert(target);
        }
    }

    /// Prove the emitted launch denies every required path before making a stand-in.
    pub(super) fn checked_rules(&self, rules: &[String]) -> io::Result<()> {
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

    pub fn args(&self, roots: &[PathBuf]) -> io::Result<Vec<String>> {
        let mut entries = vec![r#"":root"="read",":tmpdir"="write",":slash_tmp"="write",":project_roots"={"."="write"}"#.to_owned()];
        let writable = roots.iter().collect::<BTreeSet<_>>();
        for path in writable.into_iter().filter(|path| !self.0.contains(*path)) {
            entries.push(format!("{}=\"write\"", quote(path)?));
        }
        for path in &self.0 {
            entries.push(format!("{}=\"none\"", quote(path)?));
        }
        let table = format!("{FILESYSTEM}{{{}}}", entries.join(","));
        Ok(["-c", PROFILE, "-c", NETWORK, "-c", &table]
            .map(str::to_owned)
            .into())
    }
}

pub(super) fn quote(path: &Path) -> io::Result<String> {
    let quoted =
        serde_json::to_string(path).map_err(|_| io::Error::other("sandbox path is not UTF-8"))?;
    Ok(quoted.replace('\u{7f}', "\\u007f"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Both site consumers reject a relative setting, and XDG changes where tools find private data.
    #[test]
    fn site_settings_and_xdg_credentials() {
        let home = tempfile::tempdir().unwrap();
        let xdg = home.path().join("xdg");
        let bans = ReadBans::from_env(None, |key| match key {
            "HOME" => Some(home.path().to_owned()),
            "XDG_CONFIG_HOME" => Some(xdg.clone()),
            _ => None,
        })
        .unwrap();
        for path in [home.path().join(".config"), xdg] {
            assert!(bans.0.contains(&path.join("plangraph/keeper.json")));
            assert!(bans.0.contains(&path.join("plangraph/*.token")));
            assert!(!bans.0.contains(&path.join("plangraph/site.toml")));
        }
        assert!(toml::from_str::<SandboxSettings>("additional_read_bans = ['relative']").is_err());
        assert!(toml::from_str::<SandboxSettings>("additional_read_bans = ['~/stand-in']").is_ok());
    }

    /// Resolve arbitrary configured Keeper paths without opening their contents.
    #[test]
    fn configured_keeper_paths_are_denied_alongside_public_site() {
        let home = tempfile::tempdir().unwrap();
        let site = home.path().join("public-site.toml");
        let original = home.path().join("unusually named file");
        let alias = home.path().join("linked fixture");
        fs::write(&original, "stand-in").unwrap();
        std::os::unix::fs::symlink(&original, &alias).unwrap();
        fs::write(
            &site,
            "[keeper.profiles.reader]\ntoken_file = '~/linked fixture'\n",
        )
        .unwrap();
        let bans = ReadBans::load(home.path(), &site).unwrap();
        for path in [&alias, &original] {
            assert!(bans.0.contains(path), "missing {}", path.display());
        }
        assert!(!bans.0.contains(&site));
    }

    /// A site can append an alias and its target while retaining every default.
    #[test]
    fn codex_read_bans_extend_defaults_and_quote_paths() {
        let home = tempfile::tempdir().unwrap();
        let site = home.path().join(".config/plangraph/site.toml");
        fs::create_dir_all(site.parent().unwrap()).unwrap();
        let token = home.path().join("keeper token");
        let target = home.path().join("target with \"quotes\"");
        let alias = home.path().join("login link");
        fs::write(&target, "stand-in").unwrap();
        std::os::unix::fs::symlink(&target, &alias).unwrap();
        fs::write(
            &site,
            "[sandbox]\nadditional_read_bans = [\"~/login link\"]",
        )
        .unwrap();
        let bans = ReadBans::from_env(None, |name| match name {
            "HOME" => Some(home.path().into()),
            "PG_TOKEN_FILE" => Some(token.clone()),
            _ => None,
        })
        .unwrap();
        let args = bans.args(&[]).unwrap();
        let rules: toml::Table = args[5]
            .replacen("permissions.writer.filesystem=", "fs=", 1)
            .parse()
            .unwrap();
        let defaults = ReadBans::load(home.path(), &home.path().join("absent")).unwrap();
        for path in defaults.0.iter().chain([&token, &alias, &target]) {
            assert_eq!(rules["fs"][path.to_str().unwrap()].as_str(), Some("none"));
        }
        assert!(!bans.0.contains(&site));
    }

    /// Exercise real sandbox read refusal and legacy-setting precedence without a model.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires a host that can start a nested Codex sandbox"]
    fn codex_read_bans_live() {
        use std::{os::unix::fs::PermissionsExt, process::Command};

        let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let home = fixture.path();
        let file = home.join(".ssh/login with \"quotes\"");
        fs::create_dir(file.parent().unwrap()).unwrap();
        fs::write(&file, "private stand-in").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let alias = home.join("login-link");
        std::os::unix::fs::symlink(&file, &alias).unwrap();
        assert_eq!(fs::read(&alias).unwrap(), b"private stand-in");
        let args = ReadBans::load(home, &home.join("site.toml"))
            .unwrap()
            .args(&[])
            .unwrap();
        let keeper = home.join(".config/plangraph/keeper.json");
        fs::create_dir_all(keeper.parent().unwrap()).unwrap();
        fs::write(&keeper, "private stand-in").unwrap();
        let site = keeper.with_file_name("site.toml");
        fs::write(&site, "public stand-in").unwrap();
        for (path, legacy) in [
            (&file, false),
            (&alias, false),
            (&file, true),
            (&keeper, false),
            (&site, false),
        ] {
            let mut cmd = Command::new("codex");
            cmd.env_clear()
                .envs([("HOME", home), ("CODEX_HOME", home)])
                .env("PATH", env::var_os("PATH").unwrap())
                .current_dir(home)
                .arg("sandbox")
                .args(&args);
            if legacy {
                cmd.args(["-c", "sandbox_mode=\"read-only\""]);
            }
            let output = cmd
                .args(["--", "cat", "--"])
                .arg(path)
                .output()
                .expect("explicit live probe requires an installed Codex");
            if path == &site {
                assert!(output.status.success(), "{output:?}");
                assert_eq!(output.stdout, b"public stand-in");
                continue;
            }
            let error = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(1));
            assert!(output.stdout.is_empty());
            assert!(
                error.contains("Permission denied") || error.contains("No such file"),
                "{output:?}"
            );
        }
    }
}
