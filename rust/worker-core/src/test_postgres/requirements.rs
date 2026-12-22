//! Fixture requirements come from pinned spec cards and affirmative launch inputs.
use crate::{
    host_command,
    run::record::{normalize_item_key, valid_item_key},
    workspace_resolver::git_command,
};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path, time::Duration};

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
    let check = selected_check(request.get("check_cmd"))?;
    Ok(bit || check)
}

/// Read the roster sent by the package caller, including the versioned batch envelope.
pub fn request_keys(request: &Value) -> Result<Vec<String>, &'static str> {
    let card = &request["card"];
    let mut keys: Vec<_> = ["item_key", "item"]
        .into_iter()
        .filter_map(|key| card[key].as_str())
        .map(str::to_owned)
        .collect();
    if keys.iter().all(String::is_empty) {
        keys.extend(std::env::var("PLANGRAPH_SPAWN_ITEM").ok());
    }
    if let Some(roster) = card.get("item_keys").filter(|value| !value.is_null()) {
        for key in roster.as_array().ok_or("invalid batch member list")? {
            keys.push(key.as_str().ok_or("invalid batch member key")?.into());
        }
    }
    let prompt = request["prompt"].as_str().unwrap_or_default();
    if let Some(batch) = prompt
        .strip_prefix("PLANGRAPH-BATCH-INPUT-V1")
        .and_then(|rest| {
            rest.strip_prefix('\n')
                .or_else(|| rest.strip_prefix("\r\n"))
        })
    {
        let batch: Value = serde_json::from_str(batch).map_err(|_| "invalid batch input")?;
        for item in batch["items"]
            .as_array()
            .ok_or("invalid batch member list")?
        {
            keys.push(
                item["key"]
                    .as_str()
                    .ok_or("invalid batch member key")?
                    .into(),
            );
        }
    } else {
        keys.extend(brief_keys(prompt));
    }
    Ok(keys
        .into_iter()
        .filter(|key| valid_item_key(key))
        .map(|key| normalize_item_key(&key))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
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
pub struct Requirements<'a> {
    repo: Option<&'a Path>,
    tree: Option<String>,
}

impl<'a> Requirements<'a> {
    /// Non-checkout consumers can still supply an independent affirmative request bit.
    pub fn new(repo: Option<&'a Path>) -> Result<Self, &'static str> {
        let tree = repo
            .filter(|repo| repo.join(".git").symlink_metadata().is_ok())
            .map(|repo| {
                let tree = git(
                    repo,
                    &["rev-parse", "--verify", &format!("{MAIN}^{{tree}}")],
                )
                .map_err(|_| "trusted origin/main tree unavailable")?;
                Ok::<_, &'static str>(tree.trim().to_owned())
            })
            .transpose()?;
        Ok(Self { repo, tree })
    }

    /// Read only the card named by the actual key, from the pinned Git tree.
    pub fn required(&self, key: &str) -> Result<bool, &'static str> {
        let (Some(repo), Some(tree)) = (self.repo, &self.tree) else {
            return Ok(false);
        };
        let Some((project, id)) = key.split_once(':') else {
            return Ok(false);
        };
        if id.is_empty()
            || id.len() > 180
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Ok(false);
        }
        let path = format!("docs/specs/{id}.card.yaml");
        let entry = git(repo, &["ls-tree", "--full-tree", tree, "--", &path])?;
        if entry.is_empty() {
            return Ok(false);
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
            .ok_or("invalid trusted spec card entry")?;
        let text = git(repo, &["cat-file", "blob", blob])?;
        let value: Value = serde_json::from_str(&text).map_err(|_| "invalid trusted spec card")?;
        if let Some(card_project) = value.get("project") {
            if card_project
                .as_str()
                .ok_or("invalid trusted spec project")?
                != project
            {
                return Ok(false);
            }
        }
        let card = value["cards"][id]
            .as_object()
            .ok_or("trusted spec lacks its item card")?;
        selected_check(card.get("check_cmd"))
    }

    /// Check every member, even when one already declares a requirement.
    pub fn batch(&self, keys: &[String]) -> Result<bool, &'static str> {
        keys.iter()
            .try_fold(false, |required, key| Ok(self.required(key)? || required))
    }
}

/// Read literal committed objects without inheriting a caller's Git overrides.
fn git(repo: &Path, args: &[&str]) -> Result<String, &'static str> {
    let output = host_command::capture(
        git_command(repo).arg("--no-replace-objects").args(args),
        Duration::from_secs(4),
    )
    .ok()
    .filter(|out| out.status.success())
    .ok_or("trusted spec card unavailable")?;
    String::from_utf8(output.stdout).map_err(|_| "invalid trusted spec card encoding")
}

/// Recognize the managed wrapper or an explicit shell expansion of the fixture variable.
fn selected_check(value: Option<&Value>) -> Result<bool, &'static str> {
    let Some(value) = value else { return Ok(false) };
    if value.is_null() {
        return Ok(false);
    }
    let selector = value.as_str().ok_or("trusted check_cmd must be a string")?;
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
