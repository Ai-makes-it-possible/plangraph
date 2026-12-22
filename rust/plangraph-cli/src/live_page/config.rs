//! Resolve deployment paths before touching the Git tree or served files.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Component, Path, PathBuf},
};

pub(crate) const REQUIRED: [&str; 4] = [
    "PLANGRAPH_OUT",
    "PLANGRAPH_LIVE_TREE",
    "PLANGRAPH_REPO",
    "PLANGRAPH_GH_TOKEN_FILE",
];

pub(super) struct Config {
    pub tree: PathBuf,
    pub out: PathBuf,
    pub repo: String,
    pub token_file: PathBuf,
    pub state: PathBuf,
    pub workflow: String,
    pub alert_cmd: Vec<String>,
    pub grace: f64,
}

impl Config {
    /// Parse only configuration names used by the installed binary.
    pub(super) fn read(env: &BTreeMap<String, String>) -> Result<Self, String> {
        require(env)?;
        let get = |name: &str| {
            env.get(name)
                .filter(|value| !value.is_empty())
                .map(String::as_str)
        };
        let out = PathBuf::from(&env["PLANGRAPH_OUT"]);
        let tree = PathBuf::from(&env["PLANGRAPH_LIVE_TREE"]);
        let state = match get("PLANGRAPH_STATE") {
            Some(path) => PathBuf::from(path),
            None => get("XDG_STATE_HOME")
                .map(PathBuf::from)
                .or_else(|| get("HOME").map(|home| Path::new(home).join(".local/state")))
                .ok_or("PLANGRAPH_STATE is not set and no state directory is known")?
                .join("plangraph/live-follow.json"),
        };
        let state = std::path::absolute(state).map_err(|_| "invalid PLANGRAPH_STATE")?;
        let out_real = resolved(&out).map_err(|_| "invalid PLANGRAPH_OUT")?;
        let state_parent = state.parent().ok_or("invalid PLANGRAPH_STATE")?;
        let state_name = state.file_name().ok_or("invalid PLANGRAPH_STATE")?;
        let entry = resolved(state_parent)
            .map_err(|_| "invalid PLANGRAPH_STATE")?
            .join(state_name);
        let real_state = resolved(&state).map_err(|_| "invalid PLANGRAPH_STATE")?;
        if real_state.starts_with(&out_real) || entry.starts_with(&out_real) {
            return Err("PLANGRAPH_STATE must be outside PLANGRAPH_OUT".into());
        }
        let export = export_location(&entry.with_file_name("render-tree"))
            .map_err(|_| "invalid render-tree path")?;
        if overlaps(&out_real, &export) || overlaps(&out_real, &entry.with_file_name("render-tree"))
        {
            return Err("PLANGRAPH_OUT must not overlap render-tree beside PLANGRAPH_STATE".into());
        }
        let repo = env["PLANGRAPH_REPO"].clone();
        if !repo.split_once('/').is_some_and(|(owner, name)| {
            [owner, name].iter().all(|part| {
                !part.is_empty()
                    && !matches!(*part, "." | "..")
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
            })
        }) {
            return Err("PLANGRAPH_REPO must name an owner and repository".into());
        }
        let grace = get("PLANGRAPH_ALERT_GRACE_S")
            .map_or(Some(1800), |s| s.parse::<u64>().ok())
            .filter(|n| *n > 0)
            .ok_or("PLANGRAPH_ALERT_GRACE_S must be a positive integer")?;
        Ok(Self {
            tree,
            out,
            repo,
            state,
            token_file: PathBuf::from(&env["PLANGRAPH_GH_TOKEN_FILE"]),
            workflow: get("PLANGRAPH_CI_WORKFLOW_PATH")
                .unwrap_or(".github/workflows/tests.yml")
                .into(),
            alert_cmd: alert_words(get("PLANGRAPH_ALERT_CMD").unwrap_or_default())
                .ok_or("PLANGRAPH_ALERT_CMD is not a valid command line")?,
            grace: grace as f64,
        })
    }

    /// The private export lives beside the state ledger.
    pub(super) fn export(&self) -> PathBuf {
        self.state.with_file_name("render-tree")
    }
}

/// Split command words with comments disabled, preserving the previous configuration syntax.
fn alert_words(command: &str) -> Option<Vec<String>> {
    if command.contains('\0') {
        return None;
    }
    // NUL cannot appear in an exec argument and has no syntactic meaning to shlex.
    shlex::split(&command.replace('#', "\0")).map(|words| {
        words
            .into_iter()
            .map(|word| word.replace('\0', "#"))
            .collect()
    })
}

/// Share the unit install and command's required-name checks.
pub(crate) fn require(env: &BTreeMap<String, String>) -> Result<(), String> {
    for name in REQUIRED {
        if env.get(name).is_none_or(String::is_empty) {
            return Err(format!("{name} is not set"));
        }
    }
    Ok(())
}

/// Resolve existing ancestors and retain names that will be created later.
pub(super) fn resolved(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let mut result = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::ParentDir => {
                result.pop();
            }
            Component::CurDir => {}
            _ => {
                result.push(part);
                match fs::symlink_metadata(&result) {
                    Ok(_) => result = fs::canonicalize(&result)?,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(result)
}

/// Resolve an existing export, or use its entry when a dangling link will be replaced.
pub(super) fn export_location(entry: &Path) -> io::Result<PathBuf> {
    match resolved(entry) {
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && fs::symlink_metadata(entry).is_ok_and(|meta| meta.is_symlink()) =>
        {
            Ok(entry.to_owned())
        }
        result => result,
    }
}

/// Compare already-resolved directory paths at component boundaries.
pub(super) fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Read the preferred named token without including file contents in errors.
pub(super) fn read_token(path: &Path) -> Option<String> {
    let text = fs::read(path).ok()?;
    let mut keys = BTreeMap::new();
    let text = String::from_utf8_lossy(&text);
    for line in text.lines().map(str::trim) {
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim();
            let value = ['\'', '"']
                .into_iter()
                .find_map(|quote| {
                    value
                        .strip_prefix(quote)
                        .and_then(|s| s.strip_suffix(quote))
                })
                .unwrap_or(value);
            keys.insert(key.trim(), value);
        }
    }
    ["GH_TOKEN", "GITHUB_TOKEN"].iter().find_map(|key| {
        keys.get(key)
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim().to_string())
    })
}
