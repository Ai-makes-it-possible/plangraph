//! Filesystem permissions shared by Codex writers and host readiness.
use serde::Deserialize;
use std::{
    collections::BTreeSet,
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
    ".config/plangraph/*.token", ".config/plangraph/*.key", ".config/plangraph/*.pem",
    ".config/plangraph/claim-heartbeat", ".config/plangraph/plangraph.env",
    ".config/plangraph/og-memory.env", ".config/plangraph/gh-token.env",
    ".config/plangraph/land-queue.env", ".config/plangraph/render.env",
    ".config/plangraph/keeper-backup.env",
];
const PROFILE: &str = "writer";

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SandboxSettings {
    pub additional_read_bans: Vec<PathBuf>,
}

pub struct ReadBans(BTreeSet<PathBuf>);

impl ReadBans {
    /// Resolve host defaults, the site additions and token-file paths without opening them.
    pub fn current() -> io::Result<Self> {
        Self::from_env(|name| {
            env::var_os(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
    }

    /// Resolve settings using the account environment supplied by the supervisor.
    fn from_env(path: impl Fn(&str) -> Option<PathBuf>) -> io::Result<Self> {
        let home = path("HOME")
            .or_else(|| path("USERPROFILE"))
            .filter(|home| home.is_absolute())
            .ok_or_else(|| io::Error::other("account home is unavailable"))?;
        let site = path("PLANGRAPH_SITE_CONFIG")
            .unwrap_or_else(|| home.join(".config/plangraph/site.toml"));
        let mut bans = Self::load(&home, &site)?;
        for token in [path("PG_TOKEN_FILE"), path("OG_MEMORY_TOKEN_FILE")]
            .into_iter()
            .flatten()
        {
            bans.add(&match token.strip_prefix("~/") {
                Ok(relative) => home.join(relative),
                Err(_) => std::path::absolute(token)?,
            });
        }
        if let Some(codex_home) = path("CODEX_HOME") {
            bans.add(&std::path::absolute(codex_home)?.join("auth.json"));
        }
        Ok(bans)
    }

    /// Read only site settings and append additional deny paths to the built-in list.
    fn load(home: &Path, site: &Path) -> io::Result<Self> {
        #[derive(Deserialize)]
        struct Site {
            #[serde(default)]
            sandbox: SandboxSettings,
        }
        let settings = match fs::read_to_string(site) {
            Ok(text) => {
                toml::from_str::<Site>(&text)
                    .map_err(|_| io::Error::other("invalid sandbox site settings"))?
                    .sandbox
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => SandboxSettings::default(),
            Err(error) => return Err(error),
        };
        let mut bans = Self(BTreeSet::new());
        for path in HOME_BANS {
            bans.add(&home.join(path));
        }
        for path in settings.additional_read_bans {
            let path = path
                .strip_prefix("~/")
                .map(|p| home.join(p))
                .unwrap_or(path);
            if !path.is_absolute() {
                return Err(io::Error::other(
                    "sandbox additional_read_bans requires absolute or ~/ paths",
                ));
            }
            bans.add(&path);
        }
        Ok(bans)
    }

    /// Deny both the supplied path and the resolved target of any symlink.
    pub fn add(&mut self, path: &Path) {
        self.0.insert(path.into());
        if let Ok(target) = path.canonicalize() {
            self.0.insert(target);
        }
    }

    /// Build exec overrides. Some roots selects writer permissions, and None selects read-only.
    pub fn args(&self, writable: Option<&[PathBuf]>) -> io::Result<Vec<String>> {
        let mut entries = vec![r#"":root"="read""#.to_owned()];
        let network = writable.is_some();
        if let Some(roots) = writable {
            entries.extend([
                r#"":tmpdir"="write""#.into(),
                r#"":slash_tmp"="write""#.into(),
                r#"":project_roots"={"."="write"}"#.into(),
            ]);
            for path in roots.iter().collect::<BTreeSet<_>>() {
                if !self.0.contains(path) {
                    entries.push(format!("{}=\"write\"", quote(path)?));
                }
            }
        }
        for path in &self.0 {
            entries.push(format!("{}=\"none\"", quote(path)?));
        }
        Ok([
            format!("default_permissions=\"{PROFILE}\""),
            format!("permissions.{PROFILE}.network.enabled={network}"),
            format!("permissions.{PROFILE}.filesystem={{{}}}", entries.join(",")),
        ]
        .into_iter()
        .flat_map(|value| ["-c".into(), value])
        .collect())
    }
}

/// Encode a filesystem path as a quoted TOML key.
fn quote(path: &Path) -> io::Result<String> {
    let path = path
        .to_str()
        .ok_or_else(|| io::Error::other("sandbox path is not UTF-8"))?;
    serde_json::to_string(path).map_err(io::Error::other)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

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
        let bans = ReadBans::from_env(|name| match name {
            "HOME" => Some(home.path().into()),
            "PG_TOKEN_FILE" => Some(token.clone()),
            _ => None,
        })
        .unwrap();
        let args = bans.args(None).unwrap();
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
            .args(Some(&[]))
            .unwrap();
        for (path, legacy) in [(&file, false), (&alias, false), (&file, true)] {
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
            let result = cmd.args(["--", "cat", "--"]).arg(path).output();
            if result
                .as_ref()
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            {
                eprintln!("SKIP codex_read_bans_live: codex is unavailable");
                return;
            }
            let output = result.unwrap();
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
