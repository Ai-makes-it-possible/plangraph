//! Fixture requirements come from pinned spec cards and affirmative launch inputs.
use crate::{
    host_command,
    run::record::{normalize_item_key, valid_item_key},
    workspace_resolver::git_command,
    writer_batch_input,
};
use saphyr::{LoadableYamlNode, Scalar, Yaml};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub const UNAVAILABLE: &str = "postgres_test_fixture_unavailable";
const MAIN: &str = "refs/remotes/origin/main";

/// Check the additive request bit and a selected command attached to a launch request.
pub fn request_bit(request: &Value) -> Result<bool, &'static str> {
    let bit = request
        .get("requires_postgres_test_fixture")
        .map(|value| {
            value
                .as_bool()
                .ok_or("fixture requirement must be a boolean")
        })
        .transpose()?
        .unwrap_or_default();
    let check = request
        .get("check_cmd")
        .filter(|value| !value.is_null())
        .map(|value| value.as_str().ok_or("check_cmd must be a string"))
        .transpose()?;
    let check = selected_check(check)?;
    Ok(bit || check)
}

/// Read the roster sent by the package caller, including the versioned batch envelope.
pub fn request_keys(request: &Value) -> Result<Vec<String>, String> {
    let inherited = std::env::var("PLANGRAPH_SPAWN_ITEM").ok();
    let mut keys = writer_batch_input::card_keys(&request["card"], inherited.as_deref())?;
    let prompt = request["prompt"]
        .as_str()
        .ok_or("launch prompt must be a string")?;
    if let Some(batch) = writer_batch_input::decode(prompt) {
        let batch = batch?;
        writer_batch_input::require_members(&batch.items)?;
        for item in batch.items {
            writer_batch_input::validate_member_key(&item.key)?;
            keys.push(item.key);
        }
    } else {
        keys.extend(brief_keys(prompt));
    }
    Ok(keys
        .into_iter()
        .map(|key| normalize_item_key(&key))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}

/// Parse the one canonical YAML document used by spec-card consumers.
pub fn parse_card(text: &str) -> Result<Yaml<'_>, &'static str> {
    let mut docs = Yaml::load_from_str(text).map_err(|_| "invalid trusted spec card YAML")?;
    if docs.len() != 1 || docs[0].as_mapping().is_none() {
        return Err("expected one spec card mapping");
    }
    Ok(docs.remove(0))
}

/// Select the repo named by the card or the current checkout when it is omitted.
pub fn request_repo(card: &Value) -> Result<Option<&Path>, &'static str> {
    card.get("repo")
        .map(|repo| {
            repo.as_str()
                .filter(|path| !path.trim().is_empty())
                .map(Path::new)
                .ok_or("invalid launch repository path")
        })
        .transpose()
}

/// The fixed statement forms that assign a key in a plain writer brief.
pub fn brief_keys(brief: &str) -> Vec<String> {
    brief
        .lines()
        .filter_map(statement_key)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Ignore headings that do not contain an assigned plan-item key.
fn statement_key(line: &str) -> Option<String> {
    let (heading, rest) = if let Some(rest) = line.strip_prefix("### ").or(line.strip_prefix("## "))
    {
        (true, rest)
    } else {
        (
            false,
            line.strip_prefix("Plan item: ")
                .or(line.strip_prefix("Item key: "))?,
        )
    };
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || "._:-".contains(c)))
        .unwrap_or(rest.len());
    let (token, after) = rest.split_at(end);
    if !(after.is_empty() || after.starts_with([' ', '\t', '|', '\r'])) {
        return None;
    }
    let title = after.trim_start();
    let titled = heading && !title.is_empty() && !title.starts_with('|');
    let key = token.strip_suffix(':').filter(|_| titled).unwrap_or(token);
    valid_item_key(key).then(|| normalize_item_key(key))
}

/// Snapshot the trusted main tree once for the launch or feeder tick.
pub struct Requirements {
    repo: PathBuf,
    tree: String,
    deadline: Option<Instant>,
}

impl Requirements {
    /// Resolve a Git checkout root without requiring a remote-tracking main ref.
    pub fn checkout_root(repo: &Path) -> Result<PathBuf, &'static str> {
        Self::checkout_root_before(repo, None)
    }

    /// Resolve the checkout within the launch's remaining budget.
    pub fn checkout_root_before(
        repo: &Path,
        deadline: Option<Instant>,
    ) -> Result<PathBuf, &'static str> {
        let top = git(
            repo,
            &["rev-parse", "--show-toplevel"],
            deadline,
            "trusted spec repository unavailable",
        )?;
        let repo = PathBuf::from(top.trim_end_matches(['\r', '\n']));
        repo.is_absolute()
            .then_some(repo)
            .ok_or("trusted spec repository unavailable")
    }

    /// Resolve a checkout, including a Git worktree or subdirectory, and pin its origin/main tree.
    pub fn new(repo: &Path) -> Result<Self, &'static str> {
        Self::new_before(repo, None)
    }

    /// Pin the trusted tree and use the same deadline for every subsequent card read.
    pub fn new_before(repo: &Path, deadline: Option<Instant>) -> Result<Self, &'static str> {
        let repo = Self::checkout_root_before(repo, deadline)?;
        let tree = git(
            &repo,
            &["rev-parse", "--verify", &format!("{MAIN}^{{tree}}")],
            deadline,
            "trusted origin/main tree unavailable",
        )?;
        Ok(Self {
            repo,
            tree: tree.trim().to_owned(),
            deadline,
        })
    }

    /// Use the resolved checkout for the Python interpreter as well as committed cards.
    pub fn repo(&self) -> &Path {
        &self.repo
    }

    /// Read a regular file directly under docs/specs from the pinned main tree.
    pub fn spec_file(&self, name: &str) -> Result<Option<String>, &'static str> {
        if name.is_empty() || name.contains(['/', '\\']) || matches!(name, "." | "..") {
            return Err("invalid trusted spec filename");
        }
        let repo = &self.repo;
        let tree = &self.tree;
        let path = format!("docs/specs/{name}");
        let entry = git(
            repo,
            &[
                "--literal-pathspecs",
                "ls-tree",
                "--full-tree",
                tree,
                "--",
                &path,
            ],
            self.deadline,
            "trusted spec unavailable",
        )?;
        if entry.is_empty() {
            return Ok(None);
        }
        let blob = entry
            .split_once('\t')
            .and_then(|(meta, file)| {
                let mut fields = meta.split_whitespace();
                (file.trim_end() == path
                    && matches!(fields.next(), Some("100644" | "100755"))
                    && fields.next() == Some("blob"))
                .then(|| fields.next())
                .flatten()
            })
            .ok_or("invalid trusted spec entry")?;
        git(
            repo,
            &["cat-file", "blob", blob],
            self.deadline,
            "trusted spec unavailable",
        )
        .map(Some)
    }

    /// Read only the card named by the canonical item key, from the pinned Git tree.
    pub fn required(&self, key: &str) -> Result<bool, &'static str> {
        if !valid_item_key(key) {
            return Err("invalid fixture requirement item key");
        }
        let key = normalize_item_key(key);
        let (project, id) = key
            .split_once(':')
            .ok_or("invalid fixture requirement item key")?;
        let Some(text) = self.spec_file(&format!("{id}.card.yaml"))? else {
            return Ok(false);
        };
        let value = parse_card(&text)?;
        if let Some(card_project) = value.as_mapping_get("project") {
            if card_project
                .as_str()
                .ok_or("invalid trusted spec project")?
                != project
            {
                return Ok(false);
            }
        }
        let card = value
            .as_mapping_get("cards")
            .and_then(|cards| cards.as_mapping_get(id))
            .filter(|item| item.as_mapping().is_some())
            .ok_or("trusted spec lacks its item card")?;
        let selector = match card.as_mapping_get("check_cmd") {
            None | Some(Yaml::Value(Scalar::Null)) => None,
            Some(value) => Some(value.as_str().ok_or("trusted check_cmd must be a string")?),
        };
        selected_check(selector)
    }

    /// Check every member, even when one already declares a requirement.
    pub fn batch(&self, keys: &[String]) -> Result<bool, &'static str> {
        keys.iter()
            .try_fold(false, |required, key| Ok(self.required(key)? || required))
    }
}

/// Read literal committed objects without inheriting a caller's Git overrides.
fn git(
    repo: &Path,
    args: &[&str],
    deadline: Option<Instant>,
    unavailable: &'static str,
) -> Result<String, &'static str> {
    let output = host_command::capture_before(
        git_command(repo).arg("--no-replace-objects").args(args),
        Duration::from_secs(4),
        deadline,
    )
    .map_err(|error| {
        if deadline.is_some() && error.kind() == std::io::ErrorKind::TimedOut {
            "writer admission timed out reading the trusted spec"
        } else {
            unavailable
        }
    })?;
    if !output.status.success() {
        return Err(unavailable);
    }
    String::from_utf8(output.stdout).map_err(|_| "invalid trusted spec card encoding")
}

/// Recognize the managed wrapper or an explicit shell expansion of the fixture variable.
fn selected_check(selector: Option<&str>) -> Result<bool, &'static str> {
    let Some(selector) = selector else {
        return Ok(false);
    };
    let tokens = shlex::split(selector).ok_or("malformed trusted check_cmd")?;
    let wrapper = tokens
        .windows(2)
        .any(|pair| pair[0] == "host-sync" && pair[1] == "--run-writer-test-postgres");
    Ok(wrapper || references_dsn(selector))
}

/// Ignore single-quoted text, escaped dollars and longer environment variable names.
fn references_dsn(selector: &str) -> bool {
    let mut quote = None;
    let mut chars = selector.char_indices();
    while let Some((index, ch)) = chars.next() {
        match ch {
            '#' if quote.is_none()
                && (index == 0
                    || selector[..index]
                        .ends_with(|c: char| c.is_whitespace() || ";|&".contains(c))) =>
            {
                for (_, next) in chars.by_ref() {
                    if next == '\n' {
                        break;
                    }
                }
            }
            '\\' if quote != Some('\'') => {
                chars.next();
            }
            '\'' | '"' if quote == Some(ch) => quote = None,
            '\'' | '"' if quote.is_none() => quote = Some(ch),
            '$' if quote != Some('\'') => {
                let rest = &selector[index + 1..];
                let rest = rest.strip_prefix('{').unwrap_or(rest);
                if rest
                    .strip_prefix(super::POSTGRES_ENV[0])
                    .is_some_and(|tail| {
                        !tail.starts_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '_')
                    })
                {
                    return true;
                }
            }
            _ => (),
        }
    }
    false
}
