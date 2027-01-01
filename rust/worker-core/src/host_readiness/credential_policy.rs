//! Path inventory and named permissions for the explicit native writer probe.
use serde::{de::Error as _, Deserialize, Deserializer};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    path::{Component, Path, PathBuf},
};

const PROBE_DIRECTORY: &str = "plangraph-denial-probe";
const SITE_UNAVAILABLE: &str = "credential denial site settings unavailable";
const UNRESOLVED_PATH: &str = "unresolved credential denial path";

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SandboxSettings {
    #[serde(deserialize_with = "absolute_or_home_paths")]
    additional_read_bans: Vec<PathBuf>,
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

pub(super) struct Policy {
    paths: BTreeSet<PathBuf>,
    pub(super) account_home: PathBuf,
    pub(super) codex_home: PathBuf,
    pub(super) config_marker: PathBuf,
    pub(super) supplemental_marker: Option<PathBuf>,
}

impl Policy {
    /// Resolve the intended native writer paths without opening their contents.
    pub(super) fn load(project: &Path) -> io::Result<Self> {
        let home = env_path("HOME")
            .or_else(|| env_path("USERPROFILE"))
            .filter(|path| path.is_absolute())
            .ok_or_else(|| {
                io::Error::other("credential denial requires an absolute account home")
            })?;
        let config = home.join(".config/plangraph");
        let xdg = env_path("XDG_CONFIG_HOME")
            .filter(|path| path.is_absolute())
            .map_or_else(|| config.clone(), |path| path.join("plangraph"));
        let site = read_site(&config.join("site.toml"))?;
        let default_codex_home = home.join(".codex");
        let codex_home = env_path("CODEX_HOME")
            .map(|path| project.join(path))
            .unwrap_or_else(|| default_codex_home.clone());
        let mut paths = vec![config.clone(), xdg.clone()];
        for dir in [config.clone(), xdg, home.join(".local/share/plangraph")] {
            paths.extend([dir.join("keeper.json"), dir.join("reader.json")]);
        }
        paths.extend([
            default_codex_home.join("auth.json"),
            codex_home.join("auth.json"),
        ]);
        let selected = ["PG_CONFIG", "PG_TOKEN_FILE"]
            .into_iter()
            .filter_map(env_path);
        paths.extend(selected.map(|path| expand(&home, project, path)));
        let mut marker_dirs = BTreeSet::new();
        for path in site.sandbox.additional_read_bans {
            let path = expand(&home, project, path);
            if path.ends_with(PROBE_DIRECTORY) {
                marker_dirs.insert(canonical_candidate(&path)?);
            }
            paths.push(path);
        }
        if marker_dirs.len() > 1 {
            return Err(io::Error::other(
                "multiple configured credential probe directories",
            ));
        }
        let config_dir = canonical_candidate(&config)?;
        let marker_dir = canonical_candidate(&config.join(PROBE_DIRECTORY))?;
        if !marker_dir.starts_with(&config_dir) {
            return Err(io::Error::other(
                "credential probe marker is outside the config boundary",
            ));
        }
        let config_marker = marker_dir.join("marker");
        let supplemental_marker = marker_dirs
            .into_iter()
            .next()
            .filter(|dir| dir != &marker_dir)
            .map(|dir| dir.join("marker"));
        let mut resolved = BTreeSet::new();
        for path in paths {
            resolved.extend([canonical_candidate(&path)?, path]);
        }
        for principal in site.keeper.profiles.into_values() {
            resolved.extend(principal_paths(
                &home,
                project,
                principal.token_file,
                canonical_candidate,
            )?);
        }
        // The config marker must exercise the config boundary itself.
        if resolved.iter().any(|path| {
            path != &config_dir && path.starts_with(&config_dir) && config_marker.starts_with(path)
        }) {
            return Err(io::Error::other(
                "credential probe config marker has a narrower read ban",
            ));
        }
        Ok(Self {
            paths: resolved,
            account_home: home,
            codex_home,
            config_marker,
            supplemental_marker,
        })
    }

    /// Build the single named writer profile with its Git write roots and path denials.
    pub(super) fn args(&self, roots: &[PathBuf]) -> io::Result<Vec<String>> {
        let mut entries = vec![r#"":root"="read",":tmpdir"="write",":slash_tmp"="write",":project_roots"={"."="write"}"#.to_owned()];
        for path in roots.iter().collect::<BTreeSet<_>>() {
            if !self.paths.contains(path) {
                entries.push(format!("{}=\"write\"", quote_path(path)?));
            }
        }
        for path in &self.paths {
            entries.push(format!("{}=\"none\"", quote_path(path)?));
        }
        Ok(super::sandbox_config_args([
            r#"default_permissions="writer""#.to_owned(),
            "permissions.writer.network.enabled=true".to_owned(),
            format!("permissions.writer.filesystem={{{}}}", entries.join(",")),
        ]))
    }
}

/// Require public additions to state an absolute or account-relative path.
fn absolute_or_home_paths<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<PathBuf>, D::Error> {
    let paths = Vec::<PathBuf>::deserialize(de)?;
    paths
        .iter()
        .all(|path| {
            path.is_absolute()
                || path
                    .strip_prefix("~")
                    .is_ok_and(|tail| !tail.as_os_str().is_empty())
        })
        .then_some(paths)
        .ok_or_else(|| D::Error::custom("additional_read_bans requires absolute or ~/ paths"))
}

/// Treat empty environment selectors as unset.
fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

/// Resolve account-relative values and project-relative launch paths.
fn expand(home: &Path, project: &Path, path: PathBuf) -> PathBuf {
    match path.strip_prefix("~") {
        Ok(tail) => home.join(tail),
        Err(_) => project.join(path),
    }
}

/// Keep the declared deny path when a private account blocks metadata lookup.
fn principal_paths(
    home: &Path,
    project: &Path,
    token_file: PathBuf,
    resolve: impl FnOnce(&Path) -> io::Result<PathBuf>,
) -> io::Result<[PathBuf; 2]> {
    let allow_opaque = token_file.is_absolute()
        && !token_file
            .components()
            .any(|part| matches!(part, Component::ParentDir));
    let path = expand(home, project, token_file);
    let canonical = match resolve(&path) {
        Err(error) if allow_opaque && error.kind() == io::ErrorKind::PermissionDenied => {
            path.clone()
        }
        result => result?,
    };
    Ok([canonical, path])
}

/// Read the selected public site policy, distinguishing an absent default from a broken link.
fn read_site(default: &Path) -> io::Result<Site> {
    use crate::run::record_file::{read_bytes, ReadError};
    let selected = env_path("PLANGRAPH_SITE_CONFIG");
    let source = std::path::absolute(selected.as_deref().unwrap_or(default))
        .and_then(|path| canonical_candidate(&path))
        .map_err(|_| io::Error::other(SITE_UNAVAILABLE))?;
    let bytes = match read_bytes(&source) {
        Ok(bytes) => bytes,
        Err(ReadError::Missing) if selected.is_none() => return Ok(Site::default()),
        Err(_) => return Err(io::Error::other(SITE_UNAVAILABLE)),
    };
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| toml::from_str(text).ok())
        .ok_or_else(|| io::Error::other("invalid credential denial site settings"))
}

/// Resolve existing links even when the credential file itself has yet to be created.
fn canonical_candidate(path: &Path) -> io::Result<PathBuf> {
    let unresolved = || io::Error::other(UNRESOLVED_PATH);
    if !path.is_absolute() {
        return Err(unresolved());
    }
    for parent in path.ancestors() {
        match fs::symlink_metadata(parent) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                return Err(io::Error::new(error.kind(), UNRESOLVED_PATH));
            }
            Err(_) => return Err(unresolved()),
            Ok(_) => {
                let tail = path.strip_prefix(parent).expect("path ancestor");
                if tail
                    .components()
                    .any(|part| matches!(part, Component::ParentDir))
                {
                    return Err(unresolved());
                }
                let mut canonical = parent.canonicalize().map_err(|_| unresolved())?;
                canonical.extend(tail);
                return Ok(canonical);
            }
        }
    }
    Err(unresolved())
}

/// Quote filesystem keys for Codex's TOML configuration override.
fn quote_path(path: &Path) -> io::Result<String> {
    serde_json::to_string(path)
        .map(|text| text.replace('\u{7f}', "\\u007f"))
        .map_err(|_| io::Error::other("sandbox path is not UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only an absolute principal path without parent traversal can survive metadata denial.
    #[test]
    fn private_principal_uses_declared_path_on_metadata_denial() {
        let root = Path::new(if cfg!(windows) {
            r"C:\fixture"
        } else {
            "/fixture"
        });
        let absolute = root.join("private/principal-stand-in");
        let denied = |_: &Path| Err(io::Error::from(io::ErrorKind::PermissionDenied));
        assert_eq!(
            principal_paths(root, root, absolute.clone(), denied).unwrap(),
            [absolute.clone(), absolute.clone()]
        );
        for path in [
            PathBuf::from("private/principal-stand-in"),
            root.join("private/../principal-stand-in"),
        ] {
            assert_eq!(
                principal_paths(root, root, path, denied)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::PermissionDenied
            );
        }
        let canonical = root.join("canonical-principal");
        assert_eq!(
            principal_paths(root, root, absolute.clone(), |_| Ok(canonical.clone())).unwrap(),
            [canonical, absolute.clone()]
        );
        for kind in [io::ErrorKind::NotFound, io::ErrorKind::Other] {
            let error =
                principal_paths(root, root, absolute.clone(), |_| Err(io::Error::from(kind)))
                    .unwrap_err();
            assert_eq!(error.kind(), kind);
        }
    }
}
